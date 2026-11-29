use crate::{
    foundation::Foundation,
    state::{
        actions::ActionId,
        file_policy::FileMode,
        lsp::tests::{Fixture, runtime},
        markdown::Block,
        requests::Ticket,
        scenes::InsightScene,
        theme::Appearance,
        tooltip::Rect,
        type_info::{Card, Content},
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{Entity, EntityInputHandler, TestAppContext, VisualTestContext, point, size};
use serde_json::{Value, json};
use std::{
    fs,
    ops::Range,
    time::{Duration, Instant},
};

const SOURCE: &str = "const item = { size: 5 };\nconst total = item.size + 1;\n";
const TYPE: &str = "const item: { size: number }";

struct Harness {
    fixture: Fixture,
    owner: Entity<Foundation>,
    visual: VisualTestContext,
}

impl Harness {
    fn new(cx: &mut TestAppContext) -> Self {
        cx.executor().allow_parking();
        let fixture = Fixture::new(false);
        let script = fs::read_to_string(&fixture.server).unwrap()
            .replace("capabilities={}", "capabilities=dict(hoverProvider=True)")
            .replace("    if method in ('textDocument/didOpen',", r#"        send(dict(method='$/progress', params=dict(token='load', value=dict(kind='end'))))
    if method in ('textDocument/didOpen',"#)
            .replace("while True:\n    length = None", "held = []\nwhile True:\n    length = None")
            .replace("    if method == 'textDocument/didSave':", r#"    if method == 'textDocument/hover':
        with open(log + '.hover') as answer: result = json.load(answer)
        reply = dict(id=message['id'], result=result)
        if os.path.exists(log + '.hold'): held.append(reply)
        else: send(reply)
    if method == 'textDocument/didSave':
        for reply in held: send(reply)
        held.clear()
    if method == 'unused-save':"#);
        fs::write(&fixture.server, script).unwrap();
        let path = fixture.root.join("a.ts");
        fs::write(&path, SOURCE).unwrap();
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(crate::state::theme::Appearance::Dark));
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
        let mut h = Self {
            fixture,
            owner: window.root(cx).unwrap(),
            visual: VisualTestContext::from_window(window.into(), cx),
        };
        h.answer(json!({"contents":{"kind":"markdown","value":format!(
            "Documentation\n\n```typescript\n{TYPE}\n```\n\n```typescript\nconst later = 1\n```"
        )}}));
        h.until(|h| h.read(Foundation::trust_dialog_visible));
        h.owner
            .update(&mut h.visual, |view, cx| view.answer_folder_trust(true, cx));
        h.visual.update(|window, _| window.activate_window());
        h.until(|h| {
            h.read(|view| {
                view.language_server_ready()
                    && view.documents.active().is_some_and(|doc| {
                        doc.syntax.tree(doc.version).is_some()
                            && !doc.diagnostics.entries.is_empty()
                    })
            })
        });
        h.select(7..7);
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
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            self.draw();
            if ready(self) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "Type Info wait timed out (server ready {}, hover requests {}, card {})",
                self.read(Foundation::language_server_ready),
                self.requests().len(),
                self.shown()
            );
            std::thread::yield_now();
        }
    }

    fn select(&mut self, range: Range<usize>) {
        self.owner.update(&mut self.visual, |view, cx| {
            view.select_at(range.start, false, false, cx);
            if !range.is_empty() {
                view.select_at(range.end, true, false, cx);
            }
        });
        self.draw();
    }

    fn answer(&self, value: Value) {
        fs::write(
            self.fixture.log.with_extension("jsonl.hover"),
            value.to_string(),
        )
        .unwrap();
    }

    fn press(&mut self, keys: &str) {
        self.visual.simulate_keystrokes(keys);
        self.draw();
    }

    fn requests(&self) -> Vec<Value> {
        self.fixture
            .messages()
            .into_iter()
            .filter(|message| message["method"] == "textDocument/hover")
            .collect()
    }

    fn request_held(&mut self) {
        fs::write(self.fixture.log.with_extension("jsonl.hold"), "").unwrap();
        self.press("ctrl-shift-p");
        self.until(|h| h.requests().len() == 1);
    }

    fn release(&mut self) {
        fs::remove_file(self.fixture.log.with_extension("jsonl.hold")).unwrap();
        self.owner.update(&mut self.visual, |view, cx| {
            view.language_server_saved(view.documents.active.unwrap(), cx);
        });
    }

    fn pending_card(&self) -> (Card, Ticket) {
        self.read(|view| {
            let request = view.type_info_request.as_ref().unwrap();
            let key = request.key.clone();
            let card = Card {
                anchor: key.range.start,
                key,
                content: Content::Empty,
            };
            (card, request.ticket.clone())
        })
    }

    fn shown(&self) -> bool {
        self.read(|view| view.type_info.card.is_some())
    }

    fn wait_for_card(&mut self) {
        self.until(Harness::shown);
        self.draw();
        assert!(self.visual.debug_bounds("type-info").is_some());
    }

    fn show(&mut self) {
        self.press("ctrl-shift-p");
        self.wait_for_card();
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

#[gpui::test]
fn shortcut_shows_a_syntax_colored_identifier_type(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.show();
    h.read(
        |view| match &view.type_info.card.as_ref().unwrap().content {
            Content::Type(Block::Code { text, spans, .. }) => {
                assert_eq!(text.trim_end(), TYPE);
                assert!(!spans.is_empty());
            }
            _ => panic!("expected colored TypeScript"),
        },
    );
    assert_eq!(
        h.requests()[0]["params"]["position"],
        json!({"line":0,"character":6})
    );
}

#[gpui::test]
fn a_selected_member_queries_at_its_property(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let start = SOURCE.find("item.size").unwrap();
    h.select(start..start + "item.size".len());
    h.show();
    assert_eq!(
        h.requests()[0]["params"]["position"],
        json!({"line":1,"character":19})
    );
}

#[gpui::test]
fn only_the_first_hover_code_block_is_painted(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.show();
    assert!(h.visual.debug_bounds("type-info-code-0").is_some());
    assert!(h.visual.debug_bounds("type-info-code-1").is_none());
}

#[gpui::test]
fn a_null_hover_shows_no_type_information(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.answer(Value::Null);
    h.show();
    h.read(|view| {
        assert!(matches!(
            view.type_info.card.as_ref().unwrap().content,
            Content::Empty
        ))
    });
    assert!(h.visual.debug_bounds("type-info-empty").is_some());
}

#[gpui::test]
fn an_operator_without_a_probe_sends_no_request(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let operator = SOURCE.find('+').unwrap();
    h.select(operator..operator);
    h.show();
    assert!(h.visual.debug_bounds("type-info-empty").is_some());
    assert!(h.requests().is_empty());
}

#[gpui::test]
fn the_card_is_hidden_until_the_hover_answer_arrives(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.request_held();
    assert!(!h.shown());
    assert!(h.visual.debug_bounds("type-info").is_none());
    h.release();
    h.wait_for_card();
    assert!(h.visual.debug_bounds("type-info-code-0").is_some());
}

#[gpui::test]
fn escape_closes_the_card(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.show();
    h.press("escape");
    assert!(!h.shown());
}

#[gpui::test]
fn escape_cancels_a_pending_type_info_answer(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.request_held();
    let (card, ticket) = h.pending_card();
    assert!(!h.shown());
    h.press("escape");
    h.release();
    h.owner.update(&mut h.visual, |view, cx| {
        assert_eq!(
            view.documents.active().unwrap().selections,
            card.key.selections
        );
        assert!(!view.accept_type_info(card, &ticket, cx));
        assert!(view.type_info_request.is_none());
    });
    h.draw();
    assert!(!h.shown());
}

#[gpui::test]
fn moving_the_caret_closes_the_card(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.show();
    h.press("right");
    assert!(!h.shown());
    assert!(h.visual.debug_bounds("type-info").is_none());
}

#[gpui::test]
fn typing_closes_the_card(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.show();
    h.visual.simulate_input("x");
    h.draw();
    assert!(!h.shown());
}

#[gpui::test]
fn switching_tabs_closes_the_card(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.show();
    let path = h.fixture.root.join("b.ts");
    fs::write(&path, SOURCE).unwrap();
    h.owner
        .update(&mut h.visual, |view, cx| view.open_document(path, cx));
    h.until(|h| h.read(|view| view.documents.active().unwrap().path.ends_with("b.ts")));
    assert!(!h.shown());
}

#[gpui::test]
fn an_answer_after_an_edit_is_dropped(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.request_held();
    let (card, ticket) = h.pending_card();
    h.owner.update(&mut h.visual, |view, cx| {
        view.edit(
            tempest_text::EditCommand::Insert("x"),
            tempest_text::EditKind::Isolated,
            cx,
        );
        view.select_at(card.anchor, false, false, cx);
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.selections, card.key.selections);
        assert_ne!(doc.version, card.key.version);
        assert!(!view.accept_type_info(card, &ticket, cx));
    });
    h.release();
    h.until(|h| h.read(|view| view.type_info_request.is_none()));
    assert!(!h.shown());
    h.show();
    assert_eq!(h.requests().len(), 2);
}

#[gpui::test]
fn an_answer_after_a_server_restart_is_dropped(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.request_held();
    let (card, ticket) = h.pending_card();
    let epoch = h.read(|view| view.lsp_epoch);
    h.owner.update(&mut h.visual, |view, cx| {
        assert!(view.restart_language_server(cx));
        assert!(!view.accept_type_info(card, &ticket, cx));
    });
    h.until(|h| h.read(|view| view.lsp_epoch != epoch && view.language_server_ready()));
    h.release();
    assert!(!h.shown());
    h.show();
    assert_eq!(h.requests().len(), 2);
}

#[gpui::test]
fn escape_while_composing_clears_only_the_composition(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.show();
    h.visual.update(|window, app| {
        h.owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, "tiế", None, window, cx);
            assert!(view.composition().is_some());
        });
    });
    h.press("escape");
    assert!(h.shown());
    assert!(h.read(|view| view.composition().is_some()));
    // The platform consumes Escape and clears the mark through the input handler.
    h.visual.update(|window, app| {
        h.owner.update(app, |view, cx| {
            view.replace_text_in_range(None, "", window, cx)
        });
    });
    h.draw();
    h.read(|view| {
        assert!(view.composition().is_none());
        assert_eq!(
            view.documents
                .active()
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .to_string(),
            SOURCE
        );
    });
    assert!(h.shown());
}

#[gpui::test]
fn the_card_is_anchored_at_the_selection_start(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let start = SOURCE.find("item.size").unwrap();
    h.select(start..start + "item.size".len());
    h.show();
    let (anchor, area, gap, margin) = h.visual.update(|window, app| {
        h.owner.update(app, |view, cx| {
            let (anchor, area) = view.caret_anchor_rect(start, window, cx).unwrap();
            let layer = view
                .render_type_info(cx.global::<ThemeAdapter>(), window, cx)
                .unwrap();
            assert_eq!(layer.anchor, anchor);
            (anchor, area, layer.gap, layer.margin)
        })
    });
    assert_eq!(
        h.read(|view| view.type_info.card.as_ref().unwrap().anchor),
        start
    );
    let panel = h.visual.debug_bounds("type-info").unwrap();
    let ([x, y], _) = crate::state::anchored::place(
        anchor,
        [panel.size.width.into(), panel.size.height.into()],
        area,
        crate::state::anchored::Side::Below,
        gap,
        margin,
    )
    .unwrap();
    assert!(
        (f32::from(panel.origin.x) - x).abs() < 1. && (f32::from(panel.origin.y) - y).abs() < 1.,
        "panel {panel:?}, anchor {anchor:?}, area {area:?}, expected ({x}, {y})"
    );
}

#[gpui::test]
fn the_action_is_disabled_with_two_carets_and_for_large_files(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.owner.update(&mut h.visual, |view, cx| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        doc.selections
            .selections
            .push(tempest_text::Selection::caret(10));
        cx.notify();
    });
    assert!(!h.read(|view| {
        ActionId::TypeInfo
            .spec()
            .enabled(&view.action_context(), true)
    }));
    h.press("ctrl-shift-p");
    h.select(7..7);
    h.owner.update(&mut h.visual, |view, cx| {
        let mut context = view.action_context();
        let spec = ActionId::TypeInfo.spec();
        assert!(spec.enabled(&context, true));
        context.large_file = true;
        assert!(!spec.enabled(&context, true));
        view.documents
            .get_mut(view.documents.active.unwrap())
            .unwrap()
            .mode = FileMode::Large {
            size_bytes: 20_000_001,
        };
        cx.notify();
    });
    assert!(!h.read(|view| {
        ActionId::TypeInfo
            .spec()
            .enabled(&view.action_context(), true)
    }));
    h.press("ctrl-shift-p");
    assert!(h.requests().is_empty());
    assert!(!h.shown());
}

#[gpui::test]
fn the_type_info_scenes_wait_for_their_card_and_visible_hint_coverage(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let path = h.fixture.root.join("src/insight/peek.ts");
    let source = include_str!("../../../fixtures/ts-sample/src/insight/peek.ts");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, source).unwrap();
    h.visual.update(|window, app| {
        h.owner.update(app, |view, cx| {
            view.arrange_insight_scene(InsightScene::TypeInfo, window, cx);
            view.focus_editor(window, cx);
        });
    });
    h.until(|h| {
        h.read(|view| {
            view.language_server_settled()
                && ActionId::TypeInfo
                    .spec()
                    .enabled(&view.action_context(), true)
                && view.documents.active().is_some_and(|doc| {
                    doc.path.ends_with("peek.ts")
                        && doc.syntax.tree(doc.version).is_some()
                        && !doc.viewport.borrow().visible.is_empty()
                })
        })
    });
    for (scene, selector) in [
        (InsightScene::TypeInfo, "type-info-code-0"),
        (InsightScene::TypeInfoSelection, "type-info-code-0"),
        (InsightScene::TypeInfoEmpty, "type-info-empty"),
    ] {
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
            });
        });
        assert!(h.read(|view| view.document_scene_ready), "{scene:?}");
        h.wait_for_card();
        assert!(h.visual.debug_bounds(selector).is_some());
        h.owner.update(&mut h.visual, |view, _| {
            assert!(view.inlay_hints_settled());
            assert!(view.insight_scene_ready(scene));
            let doc = view
                .documents
                .get_mut(view.documents.active.unwrap())
                .unwrap();
            doc.inlay_hints.replace(0..1, Vec::new());
            assert!(!view.insight_scene_ready(scene));
        });
    }
    assert_eq!(h.requests().len(), 2);
}

fn raw_key(h: &mut Harness, key: &str) {
    // The platform IME owns keys while a mark is open; send the key without
    // GPUI's synthetic test-only character input.
    h.visual.simulate_event(gpui::KeyDownEvent {
        keystroke: gpui::Keystroke {
            key: key.into(),
            key_char: None,
            modifiers: gpui::Modifiers::default(),
        },
        is_held: false,
        prefer_character_input: false,
    });
    h.draw();
}

fn buffer_text(h: &Harness) -> String {
    h.read(|view| {
        view.documents
            .active()
            .unwrap()
            .buffer
            .as_ref()
            .unwrap()
            .to_string()
    })
}

#[gpui::test]
fn enter_and_tab_while_composing_act_only_on_the_composition_and_commit_closes(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::new(cx);
    h.show();
    h.visual.update(|window, app| {
        h.owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, "tiế", None, window, cx);
        });
    });
    h.draw();
    for key in ["enter", "tab"] {
        raw_key(&mut h, key);
        assert!(h.read(|view| view.composition().is_some()), "{key}");
        assert_eq!(buffer_text(&h), SOURCE, "{key}");
    }
    h.visual.update(|window, app| {
        h.owner.update(app, |view, cx| {
            view.replace_text_in_range(None, "tiế", window, cx)
        });
    });
    h.draw();
    let mut expected = SOURCE.to_owned();
    expected.insert_str(7, "tiế");
    assert_eq!(buffer_text(&h), expected);
    assert!(!h.shown());
}

#[gpui::test]
fn an_answer_for_a_caret_that_has_since_moved_does_not_reach_the_next_card(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::new(cx);
    h.request_held();
    let total = SOURCE.find("total").unwrap();
    h.select(total + 2..total + 2);
    h.release();
    h.until(|h| {
        !h.fixture
            .messages()
            .iter()
            .all(|message| message["method"] != "textDocument/didSave")
    });
    // Give the held reply time to reach the client while nothing is pending.
    let settle = Instant::now() + Duration::from_millis(500);
    while Instant::now() < settle {
        h.draw();
        assert!(!h.shown(), "a stale answer opened the card");
        std::thread::yield_now();
    }
    h.answer(
        json!({"contents":{"kind":"markdown","value":"```typescript\nconst total: number\n```"}}),
    );
    h.show();
    assert_eq!(h.requests().len(), 2);
    h.read(|view| {
        let card = view.type_info.card.as_ref().unwrap();
        assert_eq!(card.anchor, total + 2);
        match &card.content {
            Content::Type(Block::Code { text, .. }) => {
                assert_eq!(text.trim_end(), "const total: number")
            }
            _ => panic!("expected the type of the moved caret"),
        }
    });
}

fn caret_line(h: &mut Harness, byte: usize) -> (Rect, Rect) {
    h.visual.update(|window, app| {
        h.owner
            .read_with(app, |view, cx| view.caret_anchor_rect(byte, window, cx))
            .unwrap()
    })
}

#[gpui::test]
fn the_card_sizes_to_its_type_and_opens_below_the_caret_line(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let max_width = ThemeAdapter::new(Appearance::Dark)
        .scales
        .metric
        .hovercard_max_width;
    let start = SOURCE.find("item.size").unwrap();
    for range in [7..7, start..start + "item.size".len()] {
        h.press("escape");
        h.select(range.clone());
        h.show();
        let (anchor, area) = caret_line(&mut h, range.start);
        let card = h.visual.debug_bounds("type-info").unwrap();
        let (left, top, width) = (
            f32::from(card.origin.x),
            f32::from(card.origin.y),
            f32::from(card.size.width),
        );
        assert!(
            (left - anchor.x).abs() < 1.,
            "card {card:?} starts away from the anchor {anchor:?}"
        );
        assert!(
            width <= max_width,
            "card {card:?} is wider than {max_width}"
        );
        assert!(
            width < area.width / 2.,
            "a one-line type fills the editor: card {card:?}, area {area:?}"
        );
        assert!(
            top >= anchor.y + anchor.height,
            "card {card:?} covers the caret line {anchor:?}"
        );
    }
}

#[gpui::test]
fn the_type_sits_directly_in_the_card_without_an_inner_box(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.show();
    let card = h.visual.debug_bounds("type-info").unwrap();
    let code = h.visual.debug_bounds("type-info-code-0").unwrap();
    h.visual.update(|window, app| {
        let a = app.global::<ThemeAdapter>();
        let scale = window.scale_factor();
        let boxed = color(a.theme.color.hover_code_background);
        let inner = window.painted_quads().into_iter().find(|quad| {
            quad.background == boxed.into()
                && card.contains(&point(
                    length(quad.bounds.origin.x.as_f32() / scale + 1.),
                    length(quad.bounds.origin.y.as_f32() / scale + 1.),
                ))
        });
        assert!(inner.is_none(), "a boxed code block inside the card");
        let inset = a.theme.shadow.popover.ring.width + a.scales.space.step_3;
        assert!(
            (f32::from(code.origin.x - card.origin.x) - inset).abs() < 1.,
            "code {code:?} is not at the card padding of {card:?}"
        );
    });
}

#[gpui::test]
fn the_card_flips_above_the_caret_line_near_the_bottom(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.visual.simulate_resize(size(length(850.), length(570.)));
    h.select(0..0);
    h.visual.simulate_input(&"\n".repeat(30));
    h.draw();
    let caret = h.read(|view| view.documents.active().unwrap().selections.selections[0].head);
    h.show();
    let (anchor, _) = caret_line(&mut h, caret);
    let card = h.visual.debug_bounds("type-info").unwrap();
    assert!(f32::from(card.bottom()) <= anchor.y, "{card:?}, {anchor:?}");
    assert!(
        (f32::from(card.origin.x) - anchor.x).abs() < 1.,
        "{card:?}, {anchor:?}"
    );
}
