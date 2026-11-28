use crate::{
    foundation::Foundation,
    hover::{OPENED_LINKS, SHAPED_BYTES},
    input::tests::setup,
    state::{
        diagnostics::{Diagnostic, Severity, Target},
        hover::WordKey,
        lsp::tests::{Fixture, runtime},
        markdown,
        requests::Ticket,
        theme::Appearance,
        tooltip::Rect,
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{
    Entity, EntityInputHandler, Modifiers, MouseButton, TestAppContext, VisualTestContext, point,
};
use std::{
    ops::Range,
    sync::Arc,
    time::{Duration, Instant},
};
use tempest_lsp::{
    hover::{Markup, MarkupKind},
    lifecycle::ServerId,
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
            .replace("capabilities={}", if capability { "capabilities={'hoverProvider':True}" } else { "capabilities={}" })
            .replace("    if method == 'shutdown':", r#"    if method == 'textDocument/hover':
        mode = open(log + '.mode').read() if os.path.exists(log + '.mode') else 'normal'
        if mode == 'error': send(dict(id=message['id'], error=dict(code=-32603,message='hover error')))
        elif mode == 'closed': sys.exit(0)
        elif mode == 'null': send(dict(id=message['id'], result=None))
        elif mode != 'timeout': send(dict(id=message['id'], result=dict(contents=dict(kind='markdown',value='Symbol documentation'))))
    if method == 'shutdown':"#);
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
                "hover integration did not settle: {:?}",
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
            .filter(|m| m["method"] == "textDocument/hover")
            .count()
    }
    fn position(&mut self, range: Range<usize>) -> gpui::Point<gpui::Pixels> {
        self.v.update(|window, app| {
            self.owner.read_with(app, |view, cx| {
                let area = view.input.bounds.unwrap().1;
                let glyphs = view.input_range_bounds(range, area, window, cx).unwrap();
                point(
                    glyphs.origin.x + glyphs.size.width / 2.,
                    glyphs.origin.y + glyphs.size.height / 2.,
                )
            })
        })
    }
    fn point(&mut self, range: Range<usize>, due: bool) {
        let position = self.position(range);
        self.v.update(|window, app| {
            self.owner.update(app, |view, cx| {
                assert!(
                    window.is_window_active(),
                    "hover test window must be active"
                );
                assert!(
                    view.hover_word_at(position, window, cx).is_some(),
                    "hover point must hit a word"
                );
                view.hover_at(position, window, cx);
                if due {
                    view.diagnostic_hover.tick(
                        view.input.epoch.elapsed().as_millis() as u64 + 350,
                        350,
                        80,
                    );
                    view.sync_hover(window, cx);
                }
                cx.notify();
            })
        });
    }
    fn pending(&mut self) -> (WordKey, Ticket) {
        self.point(1..2, true);
        self.owner.update(&mut self.v, |view, _| {
            view.hover_request = None;
            let key = view.diagnostic_hover.word().unwrap().clone();
            let current = view.hover_current(&key).unwrap();
            let ticket = view.hover_documentation.slot.begin(&current);
            view.hover_documentation.requested = Some(key.clone());
            (key, ticket)
        })
    }
    fn model(&mut self, text: &str, diagnostic: bool) {
        self.owner.update(&mut self.v, |view, cx| {
            let doc = view
                .documents
                .active
                .and_then(|id| view.documents.get_mut(id))
                .unwrap();
            doc.diagnostics.entries = if diagnostic {
                Arc::new(vec![diagnostic_entry()])
            } else {
                Default::default()
            };
            cx.notify();
        });
        self.v.run_until_parked();
        let (key, ticket) = self.pending();
        let mut model = parse(text);
        markdown::color_code_blocks(&mut model);
        self.owner.update(&mut self.v, |view, cx| {
            assert!(view.accept_hover_model(key, ticket, model, cx));
        });
        self.v.run_until_parked();
    }
    /// The centre of a link's first line, as laid out in its paragraph.
    fn link(&self, id: &str) -> gpui::Point<gpui::Pixels> {
        let bounds = self
            .owner
            .read_with(&self.v, |view, _| view.tooltips.bounds_for(id))
            .unwrap_or_else(|| panic!("{id} is laid out"));
        point(
            length(bounds.x + bounds.width / 2.),
            length(bounds.y + bounds.height / 2.),
        )
    }
    fn shown(&self) -> bool {
        self.owner
            .read_with(&self.v, |view, _| view.diagnostic_hover_visible())
    }
    fn docs(&self) -> bool {
        self.owner.read_with(&self.v, |view, _| {
            view.hover_documentation.documentation.is_some()
        })
    }
    fn shutdown(&mut self) {
        if let Some(session) = self.owner.update(&mut self.v, |view, _| {
            view.take_language_server_for_shutdown()
        }) {
            runtime().block_on(session.shutdown());
        }
        self.v.run_until_parked();
    }
}
fn parse(text: &str) -> markdown::Document {
    futures::executor::block_on(markdown::parse(vec![Markup {
        kind: MarkupKind::Markdown,
        text: text.into(),
    }]))
}
fn diagnostic_entry() -> Diagnostic {
    Diagnostic {
        server: ServerId(1),
        range: 0..4,
        severity: Severity::Error,
        unnecessary: false,
        deprecated: false,
        source: Some("typescript".into()),
        code: Some("2322".into()),
        message: "Type mismatch".into(),
    }
}

#[gpui::test]
fn resting_on_a_word_requests_hover_after_the_delay(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    h.point(1..2, false);
    assert_eq!(h.requests(), 0);
    h.v.update(|window, app| {
        h.owner.update(app, |view, cx| {
            let word = view.diagnostic_hover.word().cloned();
            let target = view.diagnostic_hover.target().cloned();
            view.diagnostic_hover.hide();
            view.diagnostic_hover.point_at(target, word, false, 1000);
            view.diagnostic_hover.tick(1349, 350, 80);
            assert!(!view.diagnostic_hover.shown());
            view.sync_hover(window, cx);
            assert!(view.hover_documentation.requested.is_none());
            view.diagnostic_hover.tick(1350, 350, 80);
            view.sync_hover(window, cx);
        })
    });
    h.until(|view| view.hover_documentation.documentation.is_some());
    assert_eq!(h.requests(), 1);
    h.shutdown();
}
#[gpui::test]
fn moving_inside_the_same_word_sends_no_second_request(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    h.point(1..2, true);
    h.until(|view| view.hover_documentation.documentation.is_some());
    h.point(2..3, true);
    h.v.run_until_parked();
    assert_eq!(h.requests(), 1);
    h.shutdown();
}
#[gpui::test]
fn moving_to_another_word_cancels_the_first_request(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    std::fs::write(h.fixture.log.with_extension("jsonl.mode"), "timeout").unwrap();
    h.point(1..2, true);
    h.point(6..7, false);
    h.v.run_until_parked();
    let deadline = Instant::now() + Duration::from_secs(3);
    while !h
        .fixture
        .messages()
        .iter()
        .any(|m| m["method"] == "$/cancelRequest")
    {
        h.v.run_until_parked();
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    h.shutdown();
}
fn rejected_point(cx: &mut TestAppContext, case: &str) {
    let (_temp, owner, mut v) = setup(cx, b"word ; other");
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            let area = view.input.bounds.unwrap().1;
            let glyphs = view
                .input_range_bounds(
                    if case == "punctuation" { 5..6 } else { 4..5 },
                    area,
                    window,
                    cx,
                )
                .unwrap();
            let mut position = point(
                glyphs.origin.x + glyphs.size.width / 2.,
                glyphs.origin.y + glyphs.size.height / 2.,
            );
            match case {
                "gutter" => position.x = area.origin.x + length(1.),
                "line-end" => position.x = area.right() - length(20.),
                "last-line" => position.y = area.bottom() - length(20.),
                _ => (),
            }
            view.hover_at(position, window, cx);
            assert!(view.diagnostic_hover.word().is_none(), "{case}");
            view.diagnostic_hover.tick(10000, 350, 80);
            view.sync_hover(window, cx);
            assert!(view.hover_documentation.requested.is_none());
        })
    });
}
#[gpui::test]
fn resting_on_whitespace_requests_nothing(cx: &mut TestAppContext) {
    rejected_point(cx, "whitespace");
}
#[gpui::test]
fn resting_on_punctuation_requests_nothing(cx: &mut TestAppContext) {
    rejected_point(cx, "punctuation");
}
#[gpui::test]
fn resting_in_the_gutter_requests_nothing(cx: &mut TestAppContext) {
    rejected_point(cx, "gutter");
}
#[gpui::test]
fn resting_past_the_line_end_requests_nothing(cx: &mut TestAppContext) {
    rejected_point(cx, "line-end");
}
#[gpui::test]
fn resting_below_the_last_line_requests_nothing(cx: &mut TestAppContext) {
    rejected_point(cx, "last-line");
}
#[gpui::test]
fn an_answer_for_a_word_the_pointer_left_is_dropped(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    let (key, ticket) = h.pending();
    h.point(6..7, false);
    h.owner.update(&mut h.v, |view, cx| {
        assert!(!view.accept_hover_model(key, ticket, parse("late answer"), cx));
    });
    assert!(!h.docs());
    h.shutdown();
}
#[gpui::test]
fn an_answer_after_an_edit_is_dropped(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    let (key, ticket) = h.pending();
    h.v.simulate_input("x");
    h.owner.update(&mut h.v, |view, cx| {
        assert!(!view.accept_hover_model(key, ticket, parse("late answer"), cx));
    });
    h.shutdown();
}
#[gpui::test]
fn an_answer_after_a_restart_is_dropped(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    let (key, ticket) = h.pending();
    h.owner.update(&mut h.v, |view, cx| {
        assert!(view.restart_language_server(cx));
        assert!(!view.accept_hover_model(key, ticket, parse("old session"), cx));
    });
    h.until(|view| view.language_server_ready());
    h.shutdown();
}
#[gpui::test]
fn hover_sends_pending_edits_to_the_server_first(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    h.owner.update(&mut h.v, |view, cx| {
        view.edit(
            tempest_text::EditCommand::Insert("x"),
            tempest_text::EditKind::Isolated,
            cx,
        );
        assert!(
            !view
                .documents
                .active()
                .unwrap()
                .lsp_edits
                .as_ref()
                .unwrap()
                .is_empty()
        );
    });
    h.point(1..2, true);
    h.until(|view| view.hover_documentation.documentation.is_some());
    let messages = h.fixture.messages();
    let change = messages
        .iter()
        .position(|m| m["method"] == "textDocument/didChange")
        .unwrap();
    let request = messages
        .iter()
        .position(|m| m["method"] == "textDocument/hover")
        .unwrap();
    assert!(change < request);
    assert_eq!(messages[change]["params"]["contentChanges"][0]["text"], "x");
    h.shutdown();
}
#[gpui::test]
fn hover_is_not_requested_while_a_syntax_command_is_pending(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    h.owner.update(&mut h.v, |view, _| {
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
    h.point(1..2, true);
    h.owner.read_with(&h.v, |view, _| {
        assert!(
            view.documents
                .active()
                .unwrap()
                .syntax
                .pending_command
                .is_some()
        );
        assert!(view.hover_documentation.requested.is_none());
    });
    assert_eq!(h.requests(), 0);
    h.owner.update(&mut h.v, |view, cx| {
        view.flush_pending_command(cx);
    });
    h.point(1..2, true);
    h.until(|view| view.hover_documentation.documentation.is_some());
    assert_eq!(h.requests(), 1);
    h.shutdown();
}
#[gpui::test]
fn hover_setting_off_requests_nothing_and_keeps_the_diagnostic_card(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    h.owner.update(&mut h.v, |view, cx| {
        view.settings.hover_enabled = false;
        view.documents
            .get_mut(view.documents.active.unwrap())
            .unwrap()
            .diagnostics
            .entries = Arc::new(vec![diagnostic_entry()]);
        cx.notify();
    });
    h.v.run_until_parked();
    h.point(1..2, true);
    h.v.run_until_parked();
    assert!(h.shown());
    assert!(!h.docs());
    assert_eq!(h.requests(), 0);
    h.shutdown();
}
#[gpui::test]
fn the_card_has_one_clock_for_both_sections(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"word other");
    owner.update(&mut v, |view, _| {
        let doc = view.documents.active().unwrap();
        let word = WordKey {
            document: doc.id,
            version: doc.version,
            range: 0..4,
            selections: doc.selections.clone(),
        };
        let target = Target {
            document: doc.id,
            version: doc.version,
            diagnostic: diagnostic_entry(),
            related: vec![],
            bounds: Rect {
                x: 0.,
                y: 0.,
                width: 1.,
                height: 20.,
            },
        };
        view.diagnostic_hover
            .point_at(Some(target), Some(word.clone()), false, 0);
        view.diagnostic_hover.tick(350, 350, 80);
        assert!(view.diagnostic_hover.shown());
        assert!(!view.diagnostic_hover.point_at(None, Some(word), false, 351));
        view.diagnostic_hover.tick(431, 350, 80);
        assert!(view.diagnostic_hover.shown());
        assert!(view.diagnostic_hover.visible().is_some());
    });
}
#[gpui::test]
fn the_diagnostics_section_still_shows_after_the_existing_delay(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    h.owner.update(&mut h.v, |view, cx| {
        view.documents
            .get_mut(view.documents.active.unwrap())
            .unwrap()
            .diagnostics
            .entries = Arc::new(vec![diagnostic_entry()]);
        view.settings.hover_enabled = false;
        cx.notify();
    });
    h.v.run_until_parked();
    h.point(1..2, false);
    assert!(!h.shown());
    h.point(1..2, true);
    h.v.run_until_parked();
    assert!(h.v.debug_bounds("diagnostic-message-2322").is_some());
    h.shutdown();
}
#[gpui::test]
fn documentation_joins_a_visible_diagnostic_card_in_place(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    h.model("Documentation", true);
    assert!(h.v.debug_bounds("diagnostic-message-2322").is_some());
    assert!(h.v.debug_bounds("hover-documentation").is_some());
    assert!(h.v.debug_bounds("hover-section-separator").is_some());
    h.shutdown();
}
#[gpui::test]
fn card_shows_documentation_without_diagnostics(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    h.model("Documentation", false);
    assert!(h.shown());
    assert!(h.v.debug_bounds("hover-documentation").is_some());
    assert!(h.v.debug_bounds("hover-section-separator").is_none());
    h.shutdown();
}
#[gpui::test]
fn a_typescript_code_block_is_coloured_with_syntax_tokens(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    crate::hover::DOCUMENT_RUNS.with(|runs| runs.borrow_mut().clear());
    h.model("```typescript\nconst count = 12;\n```", false);
    h.owner.read_with(&h.v, |view, cx| {
        let model = &view
            .hover_documentation
            .documentation
            .as_ref()
            .unwrap()
            .model;
        let markdown::Block::Code { spans, .. } = &model.blocks[0] else {
            panic!()
        };
        assert!(spans.iter().any(|(_, token)| token.capture() == "keyword"));
        assert!(spans.iter().any(|(_, token)| token.capture() == "number"));
        let a = cx.global::<ThemeAdapter>();
        crate::hover::DOCUMENT_RUNS.with(|runs| {
            assert!(
                runs.borrow()
                    .iter()
                    .any(|run| run.color == color(a.theme.syntax.keyword.color))
            );
            assert!(
                runs.borrow()
                    .iter()
                    .any(|run| run.color == color(a.theme.syntax.number.color))
            );
        });
    });
    h.shutdown();
}
#[gpui::test]
fn a_long_code_line_wraps_inside_the_card(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    h.model(&format!("```text\n{}\n```", "x".repeat(500)), false);
    let card = h.v.debug_bounds("diagnostic-hover").unwrap();
    let code = h.v.debug_bounds("hover-code-0").unwrap();
    let a = ThemeAdapter::new(Appearance::Dark);
    assert!(f32::from(card.size.width) <= a.scales.metric.hovercard_max_width);
    assert!(code.size.height > length(a.scales.typography.code_sm.line * 2.));
    assert!(code.right() <= card.right());
    h.shutdown();
}
#[gpui::test]
fn truncated_documentation_ends_with_an_ellipsis_line(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    h.model(&"x".repeat(100000), false);
    assert!(h.owner.read_with(&h.v, |view, _| {
        view.hover_documentation
            .documentation
            .as_ref()
            .unwrap()
            .model
            .truncated
    }));
    assert!(h.v.debug_bounds("hover-ellipsis").is_some());
    h.shutdown();
}
#[gpui::test]
fn a_truncated_card_lays_out_at_most_the_paint_limit(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    SHAPED_BYTES.with(|count| count.set(0));
    h.model(&"x".repeat(100000), false);
    SHAPED_BYTES.with(|count| {
        assert!(
            count.get() <= markdown::PAINT_LIMIT,
            "shaped {} bytes",
            count.get()
        )
    });
    h.shutdown();
}
#[gpui::test]
fn clicking_an_https_link_opens_it_and_other_schemes_do_nothing(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    OPENED_LINKS.with(|links| links.borrow_mut().clear());
    h.model(
        "[safe](https://example.test) [inert](file:///tmp/secret)",
        false,
    );
    let safe = h.link("hover-link-0");
    h.v.simulate_click(safe, Modifiers::default());
    let inert = h.link("hover-link-3");
    h.v.simulate_click(inert, Modifiers::default());
    OPENED_LINKS.with(|links| assert_eq!(*links.borrow(), vec!["https://example.test"]));
    h.shutdown();
}
#[gpui::test]
fn resting_on_a_link_shows_its_url(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    h.model("[safe](https://example.test/real)", false);
    assert_eq!(
        h.owner
            .read_with(&h.v, |view, _| view.tooltips.content_for("hover-link-0")),
        Some(crate::state::tooltip::Content::Text(
            "https://example.test/real".into()
        ))
    );
    let link = h.link("hover-link-0");
    h.v.simulate_mouse_move(link, None, Modifiers::default());
    h.v.run_until_parked();
    std::thread::sleep(Duration::from_millis(650));
    h.owner.update(&mut h.v, |view, cx| {
        view.tooltips.tick();
        cx.notify();
    });
    h.v.run_until_parked();
    assert!(h.owner.read_with(&h.v, |view, _| view.tooltips.visible()));
    h.shutdown();
}

fn hide_case(cx: &mut TestAppContext, cause: &str) {
    let mut h = Harness::new(cx, "word other\n".repeat(30).as_str(), true);
    h.model("Documentation", false);
    assert!(h.shown());
    match cause {
        "key" => h.v.simulate_keystrokes("f3"),
        "mouse-left" | "mouse-right" => {
            let position = h.v.debug_bounds("statusbar").unwrap().center();
            h.v.simulate_mouse_down(
                position,
                if cause == "mouse-left" {
                    MouseButton::Left
                } else {
                    MouseButton::Right
                },
                Modifiers::default(),
            );
        }
        "scroll" => h
            .owner
            .update(&mut h.v, |view, cx| view.scroll_editor(0., 30., cx)),
        "selection" => h.owner.update(&mut h.v, |_, cx| {
            cx.spawn(async move |this, cx| {
                let _ = this.update(cx, |view, cx| {
                    let id = view.documents.active.unwrap();
                    view.place_navigation(id, 7, cx);
                });
            })
            .detach();
        }),
        "edit" => h.owner.update(&mut h.v, |view, cx| {
            view.edit(
                tempest_text::EditCommand::Insert("x"),
                tempest_text::EditKind::Isolated,
                cx,
            );
        }),
        "picker" => h.v.update(|window, app| {
            h.owner.update(app, |view, cx| {
                view.open_palette(window, cx);
                assert!(!view.diagnostic_hover.shown());
            })
        }),
        "composition" => {
            h.v.simulate_input("x");
            assert!(h.owner.read_with(&h.v, |view, _| {
                view.documents
                    .active()
                    .unwrap()
                    .buffer
                    .as_ref()
                    .unwrap()
                    .serialize()
                    .starts_with('x')
            }));
            h.model("Again", false);
            h.v.update(|window, app| {
                h.owner.update(app, |view, cx| {
                    view.replace_and_mark_text_in_range(None, "tiế", None, window, cx)
                })
            });
        }
        "deactivate" => h.v.deactivate_window(),
        _ => panic!("unknown hide cause"),
    }
    h.v.run_until_parked();
    assert!(!h.shown(), "card stayed after {cause}");
    assert!(!h.docs(), "documentation stayed after {cause}");
    assert!(
        h.owner
            .read_with(&h.v, |view, _| view.diagnostic_hover.word().is_none()),
        "word owner stayed after {cause}"
    );
    h.shutdown();
}
#[gpui::test]
fn key_down_hides_the_card(cx: &mut TestAppContext) {
    hide_case(cx, "key");
}
#[gpui::test]
fn mouse_down_outside_hides_the_card(cx: &mut TestAppContext) {
    hide_case(cx, "mouse-left");
    hide_case(cx, "mouse-right");
}
#[gpui::test]
fn editor_scroll_hides_the_card(cx: &mut TestAppContext) {
    hide_case(cx, "scroll");
}
#[gpui::test]
fn selection_change_hides_the_card(cx: &mut TestAppContext) {
    hide_case(cx, "selection");
}
#[gpui::test]
fn document_edit_hides_the_card(cx: &mut TestAppContext) {
    hide_case(cx, "edit");
}
#[gpui::test]
fn opening_a_picker_hides_the_card(cx: &mut TestAppContext) {
    hide_case(cx, "picker");
}
#[gpui::test]
fn composition_start_hides_the_card(cx: &mut TestAppContext) {
    hide_case(cx, "composition");
}
#[gpui::test]
fn window_deactivation_hides_the_card(cx: &mut TestAppContext) {
    hide_case(cx, "deactivate");
}

#[gpui::test]
fn server_stop_hides_the_documentation_section(cx: &mut TestAppContext) {
    for diagnostic in [false, true] {
        let mut h = Harness::new(cx, "word other", true);
        h.model("Documentation", diagnostic);
        h.owner.update(&mut h.v, |view, cx| {
            view.receive_language_event(
                view.lsp_epoch,
                crate::state::lsp::Event::State {
                    server: ServerId(999),
                    state: tempest_lsp::lifecycle::State::Starting,
                    connection: None,
                },
                cx,
            );
        });
        h.v.run_until_parked();
        assert!(!h.docs());
        assert_eq!(h.shown(), diagnostic);
        h.shutdown();
    }
}
#[gpui::test]
fn pointer_can_travel_from_the_word_to_the_card(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    h.model("Documentation", false);
    let card = h.v.debug_bounds("diagnostic-hover").unwrap();
    let outside = point(card.left() + length(10.), card.top() - length(2.));
    h.v.simulate_mouse_move(outside, None, Modifiers::default());
    h.v.simulate_mouse_move(card.center(), None, Modifiers::default());
    h.owner.update(&mut h.v, |view, cx| {
        view.diagnostic_hover
            .tick(view.input.epoch.elapsed().as_millis() as u64 + 81, 350, 80);
        cx.notify();
    });
    h.v.run_until_parked();
    assert!(h.shown());
    h.shutdown();
}
#[gpui::test]
fn absent_hover_capability_sends_nothing(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", false);
    h.point(1..2, true);
    h.v.run_until_parked();
    assert_eq!(h.requests(), 0);
    assert!(!h.docs());
    h.shutdown();
}
#[gpui::test]
fn no_server_shows_only_diagnostics(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"word other");
    owner.update(&mut v, |view, cx| {
        view.documents
            .get_mut(view.documents.active.unwrap())
            .unwrap()
            .diagnostics
            .entries = Arc::new(vec![diagnostic_entry()]);
        cx.notify();
    });
    v.run_until_parked();
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            let target = view.diagnostic_targets[0].clone();
            view.hover_at(
                point(length(target.bounds.x + 1.), length(target.bounds.y + 1.)),
                window,
                cx,
            );
            view.diagnostic_hover.tick(
                view.input.epoch.elapsed().as_millis() as u64 + 350,
                350,
                80,
            );
            view.sync_hover(window, cx);
            assert!(view.lsp_session.is_none());
            assert!(view.diagnostic_hover.visible().is_some());
            assert!(view.hover_request.is_none());
        })
    });
}
#[gpui::test]
fn large_file_sends_nothing(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    let large = h.fixture.root.join("large.ts");
    std::fs::File::create(&large)
        .unwrap()
        .set_len(20_000_001)
        .unwrap();
    h.owner
        .update(&mut h.v, |view, cx| view.open_document(large, cx));
    h.until(|view| {
        view.documents
            .active()
            .is_some_and(|doc| !doc.mode.language_features_enabled())
    });
    let before = h.requests();
    h.v.update(|window, app| {
        h.owner.update(app, |view, cx| {
            view.hover_at(point(length(100.), length(100.)), window, cx);
            view.diagnostic_hover.tick(10000, 350, 80);
            view.sync_hover(window, cx);
            assert!(view.hover_request.is_none());
        })
    });
    assert_eq!(h.requests(), before);
    h.shutdown();
}
#[gpui::test]
fn hover_works_in_a_read_only_document(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    h.owner.update(&mut h.v, |view, _| {
        view.documents
            .get_mut(view.documents.active.unwrap())
            .unwrap()
            .read_only_reason = Some("Dependency".into());
    });
    h.point(1..2, true);
    h.until(|view| view.hover_documentation.documentation.is_some());
    assert!(h.shown());
    assert_eq!(h.requests(), 1);
    h.shutdown();
}
#[gpui::test]
fn leaving_the_document_hides_the_card(cx: &mut TestAppContext) {
    for cause in ["tab", "switcher", "quick-open", "close", "jump"] {
        let mut h = Harness::new(cx, "word other", true);
        let first = h
            .owner
            .read_with(&h.v, |view, _| view.documents.active.unwrap());
        let other = h.fixture.root.join("b.ts");
        std::fs::write(&other, "another").unwrap();
        h.owner
            .update(&mut h.v, |view, cx| view.open_document(other.clone(), cx));
        let expected = std::fs::canonicalize(&other).unwrap();
        h.until(|view| {
            view.documents
                .active()
                .is_some_and(|doc| doc.path == expected && doc.buffer.is_some())
        });
        let second = h
            .owner
            .read_with(&h.v, |view, _| view.documents.active.unwrap());
        h.v.update(|window, app| {
            h.owner
                .update(app, |view, cx| view.switch_document(first, window, cx))
        });
        h.v.run_until_parked();
        h.model("Documentation", false);
        match cause {
            "tab" => {
                let selector: &'static str =
                    Box::leak(format!("document-tab-{second}").into_boxed_str());
                let tab = h.v.debug_bounds(selector).unwrap();
                h.v.simulate_click(tab.center(), Modifiers::default());
            }
            "switcher" => h.v.simulate_keystrokes("ctrl-tab enter"),
            "quick-open" => {
                // Exercise the accepted row's open path without a key hide masking freshness.
                h.owner
                    .update(&mut h.v, |view, cx| view.open_document(other.clone(), cx));
            }
            "close" => h
                .owner
                .update(&mut h.v, |view, cx| view.close_tab_action(cx)),
            "jump" => {
                let key = tempest_project::DocumentKey::new(&other).unwrap();
                h.owner.update(&mut h.v, |_, cx| {
                    cx.spawn(async move |this, cx| {
                        let _ = this.update(cx, |view, cx| {
                            let id = view.documents.activate_navigation(&key, None).unwrap();
                            view.place_navigation(id, 0, cx);
                        });
                    })
                    .detach();
                });
            }
            _ => unreachable!(),
        }
        h.until(|view| view.documents.active == Some(second));
        assert!(!h.shown(), "{cause}");
        assert!(
            h.owner
                .read_with(&h.v, |view, _| view.diagnostic_hover.word().is_none()),
            "{cause}: stale word owner"
        );
        assert!(!h.docs(), "{cause}");
        h.shutdown();
    }
}
#[gpui::test]
fn markdown_blocks_paint_with_their_tokens(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    crate::hover::DOCUMENT_RUNS.with(|runs| runs.borrow_mut().clear());
    h.model("**Strong** and *emphasis* with `inline`.\n\n[link](https://example.test)\n\n```text\ncode\n```", false);
    h.v.update(|window, app| {
        let a = app.global::<ThemeAdapter>();
        assert!(
            window
                .painted_quads()
                .iter()
                .any(|q| q.background == color(a.theme.color.hover_code_background).into())
        );
        crate::hover::DOCUMENT_RUNS.with(|runs| {
            let runs = runs.borrow();
            assert!(runs.iter().any(|run| run.font.weight.0 == 600.));
            assert!(
                runs.iter()
                    .any(|run| run.font.style == gpui::FontStyle::Italic)
            );
            assert!(runs.iter().any(|run| run.font.family == a.code_family()));
            assert!(runs.iter().all(|run| run.background_color.is_none()));
            assert!(runs.iter().any(|run| {
                run.color == color(a.theme.color.hover_link)
                    && run.underline.is_some_and(|underline| {
                        underline.color == Some(color(a.theme.color.hover_link))
                    })
            }));
        });
    });
    h.shutdown();
}
#[gpui::test]
fn a_card_taller_than_the_limit_scrolls_under_the_pointer(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    h.model(&"paragraph\n\n".repeat(100), false);
    let card = h.v.debug_bounds("diagnostic-hover").unwrap();
    let a = ThemeAdapter::new(Appearance::Dark);
    assert!(f32::from(card.size.height) <= a.scales.metric.hovercard_max_height);
    let maximum = h
        .owner
        .read_with(&h.v, |view, _| view.hover_scroll.max_offset().y);
    assert!(maximum > length(0.));
    let before = h
        .owner
        .read_with(&h.v, |view, _| view.hover_scroll.offset().y);
    h.v.simulate_event(gpui::ScrollWheelEvent {
        source: Default::default(),
        position: card.center(),
        delta: gpui::ScrollDelta::Pixels(point(length(0.), length(-60.))),
        modifiers: Modifiers::default(),
        touch_phase: gpui::TouchPhase::Moved,
    });
    h.v.run_until_parked();
    let after = h
        .owner
        .read_with(&h.v, |view, _| view.hover_scroll.offset().y);
    assert!(after < before);
    assert!(h.shown());
    h.v.update(|window, app| {
        let a = app.global::<ThemeAdapter>();
        assert!(
            window
                .painted_quads()
                .iter()
                .any(|q| q.background == color(a.theme.color.scrollbar_thumb).into())
        );
    });
    h.shutdown();
}

#[gpui::test]
fn a_failed_request_leaves_the_card_as_it_was(cx: &mut TestAppContext) {
    for mode in ["error", "timeout"] {
        let mut h = Harness::new(cx, "word other", true);
        std::fs::write(h.fixture.log.with_extension("jsonl.mode"), mode).unwrap();
        h.owner.update(&mut h.v, |view, cx| {
            view.documents
                .get_mut(view.documents.active.unwrap())
                .unwrap()
                .diagnostics
                .entries = Arc::new(vec![diagnostic_entry()]);
            cx.notify();
        });
        h.v.run_until_parked();
        let before = crate::hover::FAILED_REQUESTS.with(|count| count.get());
        h.point(1..2, true);
        h.until(|_| crate::hover::FAILED_REQUESTS.with(|count| count.get()) > before);
        assert!(h.shown(), "{mode}");
        assert!(!h.docs(), "{mode}");
        h.owner.read_with(&h.v, |view, _| {
            assert_eq!(
                view.diagnostic_hover.visible().unwrap().diagnostic,
                diagnostic_entry()
            );
        });
        // A closed UI reply is the same completion boundary, without a server-stop event.
        let (reply, incoming) = tokio::sync::oneshot::channel();
        drop(reply);
        let closed = runtime().block_on(incoming);
        assert!(crate::hover::hover_answer(closed, false).is_none());
        assert!(h.shown());
        h.shutdown();
    }
}

impl Harness {
    fn caret_model(&mut self, text: &str) {
        self.owner.update(&mut self.v, |view, cx| {
            assert!(view.show_hover(cx));
            view.hover_request = None;
            let word = view.diagnostic_hover.word().unwrap().clone();
            let current = view.hover_current(&word).unwrap();
            let ticket = view.hover_documentation.slot.begin(&current);
            assert!(view.accept_hover_model(word, ticket, parse(text), cx));
        });
        self.v.run_until_parked();
    }
    fn caret_line(&mut self, line: usize) {
        self.owner.update(&mut self.v, |view, cx| {
            let id = view.documents.active.unwrap();
            let byte = view
                .documents
                .active()
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .line_to_byte(line);
            view.place_navigation(id, byte, cx);
        });
        self.v.run_until_parked();
    }
    fn caret_anchor(&mut self) -> Rect {
        self.v.update(|window, app| {
            self.owner
                .read_with(app, |view, cx| view.hover_word_bounds(window, cx).unwrap())
        })
    }
    fn find_with_editor_focus(&mut self) {
        self.v.simulate_keystrokes("cmd-f");
        self.v.update(|window, app| {
            self.owner
                .update(app, |view, cx| view.focus_editor(window, cx))
        });
        self.v.run_until_parked();
        assert!(self.owner.read_with(&self.v, |view, _| view.find_open()));
    }
}
#[gpui::test]
fn show_hover_anchors_the_card_below_the_caret_line(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other\n".repeat(100).as_str(), true);
    h.caret_line(5);
    h.caret_model("Documentation");
    let anchor = h.caret_anchor();
    let card = h.v.debug_bounds("diagnostic-hover").unwrap();
    let a = ThemeAdapter::new(Appearance::Dark);
    assert_eq!(
        f32::from(card.top()),
        anchor.y + anchor.height + a.scales.metric.anchored_gap
    );
    assert_eq!(
        h.owner
            .read_with(&h.v, |view, _| view.diagnostic_card_bounds.get().x),
        anchor.x
    );
    let expected = h.v.update(|window, _| {
        window
            .pixel_snap_bounds(gpui::Bounds::new(
                point(length(anchor.x), length(anchor.y)),
                gpui::size(length(anchor.width), length(anchor.height)),
            ))
            .left()
    });
    assert_eq!(card.left(), expected);
    assert!(
        !h.owner
            .read_with(&h.v, |view, _| view.action_context().popup_open)
    );
    h.shutdown();
}
#[gpui::test]
fn show_hover_flips_above_at_the_bottom_of_the_editor(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other\n".repeat(100).as_str(), true);
    let last = h.owner.read_with(&h.v, |view, cx| {
        let s = &cx.global::<ThemeAdapter>().scales;
        ((f32::from(view.input.bounds.unwrap().1.size.height) - s.space.step_1)
            / s.typography.code_md.line)
            .floor() as usize
            - 1
    });
    h.caret_line(last);
    h.caret_model("Documentation\n\nSecond line");
    let anchor = h.caret_anchor();
    let card = h.v.debug_bounds("diagnostic-hover").unwrap();
    let a = ThemeAdapter::new(Appearance::Dark);
    assert_eq!(
        f32::from(card.bottom()),
        anchor.y - a.scales.metric.anchored_gap
    );
    h.shutdown();
}
#[gpui::test]
fn show_hover_shows_diagnostics_at_once_and_documentation_on_arrival(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    std::fs::write(h.fixture.log.with_extension("jsonl.mode"), "timeout").unwrap();
    h.owner.update(&mut h.v, |view, cx| {
        assert!(view.show_hover(cx));
        assert!(view.diagnostic_hover.visible().is_some());
        assert!(view.hover_documentation.documentation.is_none());
    });
    h.v.run_until_parked();
    assert!(h.shown());
    let origin = h.v.debug_bounds("diagnostic-hover").unwrap().origin;
    h.owner.update(&mut h.v, |view, cx| {
        view.hover_request = None;
        let word = view.diagnostic_hover.word().unwrap().clone();
        let ticket = view
            .hover_documentation
            .slot
            .begin(&view.hover_current(&word).unwrap());
        assert!(view.accept_hover_model(word, ticket, parse("Documentation"), cx));
    });
    h.v.run_until_parked();
    assert!(h.v.debug_bounds("hover-documentation").is_some());
    assert!(h.v.debug_bounds("hover-section-separator").is_some());
    assert_eq!(h.v.debug_bounds("diagnostic-hover").unwrap().origin, origin);
    h.shutdown();
}
#[gpui::test]
fn show_hover_runs_a_pending_syntax_command_first(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "(word)", true);
    h.owner.update(&mut h.v, |view, cx| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        doc.syntax.pending_command = Some(crate::state::syntax::PendingCommand {
            id: crate::state::syntax::SyntaxCommand::MoveToMatchingBracket,
            version: doc.version,
            deadline: Duration::from_secs(1000),
        });
        assert!(view.show_hover(cx));
        let doc = view.documents.active().unwrap();
        assert!(doc.syntax.pending_command.is_none());
        assert_eq!(doc.selections.selections[0].head, 5);
        assert_eq!(view.diagnostic_hover.word().unwrap().range, 5..5);
    });
    h.until(|view| view.hover_documentation.documentation.is_some());
    let request = h
        .fixture
        .messages()
        .into_iter()
        .find(|m| m["method"] == "textDocument/hover")
        .unwrap();
    assert_eq!(request["params"]["position"]["character"], 5);
    h.shutdown();
}
#[gpui::test]
fn escape_closes_find_when_hover_has_no_painted_content(cx: &mut TestAppContext) {
    for case in ["disabled", "null", "pending", "error", "large"] {
        let mut h = Harness::new(cx, "word other", true);
        h.find_with_editor_focus();
        h.owner.update(&mut h.v, |view, _| {
            view.settings.hover_enabled = case != "disabled";
            let id = view.documents.active.unwrap();
            let doc = view.documents.get_mut(id).unwrap();
            doc.diagnostics.entries = Arc::new(vec![]);
            if case == "large" {
                doc.mode = crate::state::file_policy::FileMode::Large {
                    size_bytes: 20_000_001,
                };
                view.lsp_attached.remove(&id);
            }
        });
        std::fs::write(
            h.fixture.log.with_extension("jsonl.mode"),
            if case == "pending" { "timeout" } else { case },
        )
        .unwrap();
        let completed = crate::hover::ANSWER_CALLS.with(|n| n.get());
        h.point(1..2, true);
        if matches!(case, "null" | "error") {
            h.until(|_| crate::hover::ANSWER_CALLS.with(|n| n.get()) > completed);
        }
        assert!(
            h.owner
                .read_with(&h.v, |view, _| view.diagnostic_hover.shown()),
            "{case}"
        );
        assert!(!h.shown(), "{case}");
        h.v.simulate_keystrokes("escape");
        assert!(
            h.owner.read_with(&h.v, |view, _| !view.find_open()),
            "{case}: empty hover consumed Escape"
        );
        h.shutdown();
    }
}
#[gpui::test]
fn escape_hides_the_caret_card_and_keeps_the_find_bar_open(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    h.find_with_editor_focus();
    h.caret_model("Documentation");
    h.v.simulate_keystrokes("escape");
    assert!(!h.shown());
    assert!(h.owner.read_with(&h.v, |view, _| view.find_open()));
    h.shutdown();
}
#[gpui::test]
fn a_second_escape_closes_the_find_bar(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    h.find_with_editor_focus();
    h.caret_model("Documentation");
    h.v.simulate_keystrokes("escape");
    assert!(h.owner.read_with(&h.v, |view, _| view.find_open()));
    h.v.simulate_keystrokes("escape");
    assert!(h.owner.read_with(&h.v, |view, _| !view.find_open()));
    h.shutdown();
}
#[gpui::test]
fn escape_with_three_carets_collapses_them_and_hides_the_card(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    h.owner.update(&mut h.v, |view, cx| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        doc.selections = tempest_text::SelectionSet {
            selections: [0, 2, 6]
                .into_iter()
                .map(tempest_text::Selection::caret)
                .collect(),
        };
        let word = WordKey {
            document: doc.id,
            version: doc.version,
            range: 0..0,
            selections: doc.selections.clone(),
        };
        let target = Target {
            document: doc.id,
            version: doc.version,
            diagnostic: doc.diagnostics.entries[0].clone(),
            related: vec![],
            bounds: Rect::default(),
        };
        view.diagnostic_hover
            .show_at_caret(Some(target), Some(word), 0);
        cx.notify();
    });
    h.v.run_until_parked();
    assert!(h.shown());
    h.v.simulate_keystrokes("escape");
    assert_eq!(
        h.owner.read_with(&h.v, |view, _| view
            .documents
            .active()
            .unwrap()
            .selections
            .selections
            .len()),
        1
    );
    assert!(!h.shown());
    h.shutdown();
}
#[gpui::test]
fn show_hover_is_disabled_during_a_composition(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    h.v.simulate_input("x");
    assert!(h.owner.read_with(&h.v, |view, _| {
        view.documents
            .active()
            .unwrap()
            .buffer
            .as_ref()
            .unwrap()
            .serialize()
            .starts_with('x')
    }));
    h.v.update(|window, app| {
        h.owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, "tiế", None, window, cx);
            assert!(
                !crate::state::actions::ActionId::ShowHover
                    .spec()
                    .enabled(&view.action_context(), true)
            );
            assert!(!view.show_hover(cx));
        })
    });
    h.v.simulate_keystrokes("f1");
    assert_eq!(h.requests(), 0);
    assert!(
        h.owner
            .read_with(&h.v, |view, _| view.composition().is_some())
    );
    h.shutdown();
}
#[gpui::test]
fn show_hover_is_disabled_with_several_carets(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    h.owner.update(&mut h.v, |view, cx| {
        view.documents
            .get_mut(view.documents.active.unwrap())
            .unwrap()
            .selections = tempest_text::SelectionSet {
            selections: vec![
                tempest_text::Selection::caret(0),
                tempest_text::Selection::caret(5),
            ],
        };
        assert!(!view.show_hover(cx));
        cx.notify();
    });
    h.v.run_until_parked();
    h.v.simulate_keystrokes("f1");
    assert_eq!(h.requests(), 0);
    assert!(!h.shown());
    h.shutdown();
}
#[gpui::test]
fn the_caret_card_follows_scrolling_and_hides_when_its_line_leaves_the_view(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::new(cx, "word other\n".repeat(200).as_str(), true);
    h.caret_line(20);
    h.caret_model("Documentation");
    let before = h.v.debug_bounds("diagnostic-hover").unwrap();
    h.owner
        .update(&mut h.v, |view, cx| view.scroll_editor(0., 20., cx));
    h.v.run_until_parked();
    let after = h.v.debug_bounds("diagnostic-hover").unwrap();
    assert_eq!(before.origin.y - length(20.), after.origin.y);
    let position = h.owner.read_with(&h.v, |view, _| {
        view.input.bounds.unwrap().1.bottom_right() - point(length(20.), length(20.))
    });
    h.v.simulate_event(gpui::ScrollEvent {
        position,
        delta: gpui::ScrollDelta::Pixels(point(length(0.), length(-20.))),
        modifiers: Modifiers::default(),
        touch_phase: gpui::TouchPhase::Moved,
        source: Default::default(),
    });
    h.v.run_until_parked();
    assert_eq!(
        h.v.debug_bounds("diagnostic-hover").unwrap().origin.y,
        after.origin.y - length(20.)
    );
    h.owner
        .update(&mut h.v, |view, cx| view.scroll_editor(0., 1000., cx));
    h.v.run_until_parked();
    assert!(!h.shown());
    assert!(!h.docs());
    assert!(
        h.owner
            .read_with(&h.v, |view, _| view.diagnostic_hover.word().is_none())
    );
    h.shutdown();
}
#[gpui::test]
fn pointer_moves_do_not_hide_the_caret_card(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    h.caret_model("Documentation");
    let position = h.position(6..7);
    h.v.simulate_mouse_move(position, None, Modifiers::default());
    h.owner.update(&mut h.v, |view, cx| {
        view.diagnostic_hover.tick(10000, 350, 80);
        cx.notify();
    });
    h.v.run_until_parked();
    assert!(h.shown());
    assert!(
        h.owner
            .read_with(&h.v, |view, _| view.diagnostic_hover.caret_anchored())
    );
    h.shutdown();
}
#[gpui::test]
fn typing_hides_the_caret_card_and_reaches_the_document(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    h.caret_model("Documentation");
    h.v.simulate_keystrokes("x");
    assert!(h.owner.read_with(&h.v, |view, _| {
        view.documents
            .active()
            .unwrap()
            .buffer
            .as_ref()
            .unwrap()
            .serialize()
            .starts_with('x')
    }));
    assert!(!h.shown());
    assert!(h.owner.read_with(&h.v, |view, _| view.popup.is_none()
        && view.line_input.is_none()));
    h.shutdown();
}
#[gpui::test]
fn a_click_in_the_card_does_not_move_the_caret(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    h.caret_model("Documentation");
    let before = h.owner.read_with(&h.v, |view, _| {
        view.documents.active().unwrap().selections.clone()
    });
    let card = h.v.debug_bounds("diagnostic-hover").unwrap();
    h.v.simulate_click(card.center(), Modifiers::default());
    assert_eq!(
        h.owner.read_with(&h.v, |view, _| view
            .documents
            .active()
            .unwrap()
            .selections
            .clone()),
        before
    );
    assert!(h.shown());
    h.shutdown();
}
#[gpui::test]
fn f1_is_bound_to_show_hover(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    h.owner.update(&mut h.v, |view, _| {
        view.settings.hover_enabled = false;
        view.documents
            .get_mut(view.documents.active.unwrap())
            .unwrap()
            .read_only_reason = Some("Dependency".into());
    });
    let action = crate::state::actions::ActionId::ShowHover.spec();
    assert!(action.is_built());
    assert_eq!(action.shortcut.as_ref().unwrap().keystroke(), "f1");
    h.v.simulate_keystrokes("f1");
    h.until(|view| view.hover_documentation.documentation.is_some());
    assert!(
        h.owner
            .read_with(&h.v, |view, _| view.diagnostic_hover.caret_anchored())
    );
    assert_eq!(h.requests(), 1);
    h.shutdown();
}
#[gpui::test]
fn a_mouse_hover_card_still_hides_on_wheel_scroll(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other\n".repeat(100).as_str(), true);
    h.model("Documentation", false);
    let position = h.owner.read_with(&h.v, |view, _| {
        view.input.bounds.unwrap().1.bottom_right() - point(length(20.), length(20.))
    });
    h.v.simulate_event(gpui::ScrollEvent {
        position,
        delta: gpui::ScrollDelta::Pixels(point(length(0.), length(-20.))),
        modifiers: Modifiers::default(),
        touch_phase: gpui::TouchPhase::Moved,
        source: Default::default(),
    });
    h.v.run_until_parked();
    assert!(!h.shown());
    assert!(!h.docs());
    h.shutdown();
}

#[gpui::test]
fn a_server_exit_during_a_hover_request_shows_no_documentation_and_hover_returns_after_restart(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::new(cx, "word other", true);
    let generation = h.owner.read_with(&h.v, |view, _| {
        view.lsp_status.connection.as_ref().unwrap().generation
    });
    std::fs::write(h.fixture.log.with_extension("jsonl.mode"), "closed").unwrap();
    h.point(1..2, true);
    h.until(|view| {
        view.lsp_status
            .connection
            .as_ref()
            .is_some_and(|c| c.generation != generation)
    });
    assert!(!h.docs());
    let crashed = h.requests();
    assert!(crashed >= 1);
    std::fs::write(h.fixture.log.with_extension("jsonl.mode"), "normal").unwrap();
    h.point(7..8, true);
    h.until(|view| view.hover_documentation.documentation.is_some());
    assert!(h.requests() > crashed);
    h.shutdown();
}
#[gpui::test]
fn a_long_documentation_never_squeezes_the_diagnostic_message(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    let message = "The signature '(backend: SessionBackend, id: string): Promise<Session | undefined>' of 'loadSession' is deprecated, so this message wraps over several lines of the card.";
    let mut separator_offset = Vec::new();
    for documentation in ["Documentation".to_owned(), "paragraph\n\n".repeat(100)] {
        h.owner.update(&mut h.v, |view, cx| {
            let doc = view
                .documents
                .get_mut(view.documents.active.unwrap())
                .unwrap();
            let mut entry = diagnostic_entry();
            entry.message = message.into();
            doc.diagnostics.entries = Arc::new(vec![entry]);
            cx.notify();
        });
        h.v.run_until_parked();
        let (key, ticket) = h.pending();
        let model = parse(&documentation);
        h.owner.update(&mut h.v, |view, cx| {
            assert!(view.accept_hover_model(key, ticket, model, cx));
        });
        h.v.run_until_parked();
        let card = h.v.debug_bounds("diagnostic-hover").unwrap();
        let separator = h.v.debug_bounds("hover-section-separator").unwrap();
        separator_offset.push(separator.top() - card.top());
    }
    assert_eq!(
        separator_offset[0], separator_offset[1],
        "a scrolling card keeps the full height of its message"
    );
    h.shutdown();
}
#[gpui::test]
fn text_after_inline_code_flows_on_with_the_link_that_follows_it(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    h.model(
        &format!("`load` {} [ref](https://example.test)", "word ".repeat(40)),
        false,
    );
    let documentation = h.v.debug_bounds("hover-documentation").unwrap();
    let link = h
        .owner
        .read_with(&h.v, |view, _| view.tooltips.bounds_for("hover-link-2"))
        .unwrap();
    assert!(
        length(link.x) > documentation.left(),
        "the link follows the last word instead of starting its own line: {link:?} in {documentation:?}"
    );
    h.shutdown();
}

/// The width left for text inside a card of `max_width`.
pub(crate) fn content_width(a: &ThemeAdapter, max_width: f32) -> f32 {
    max_width - a.scales.space.step_3 * 2. - a.theme.shadow.popover.ring.width * 2.
}
/// `prefix` then `unit` repeated until the text is too wide for one line of `width`
/// and narrow enough for two; returns the repeated units and the text's width.
pub(crate) fn two_line_text(
    v: &mut VisualTestContext,
    prefix: (&str, gpui::Font),
    unit: (&str, gpui::Font),
    size: f32,
    width: f32,
) -> (String, gpui::Pixels) {
    v.update(|window, _| {
        let mut units = String::new();
        loop {
            units.push_str(unit.0);
            let run = |len, font: &gpui::Font| gpui::TextRun {
                len,
                font: font.clone(),
                ..Default::default()
            };
            let shaped = window.text_system().shape_line(
                format!("{}{units}", prefix.0).into(),
                length(size),
                &[run(prefix.0.len(), &prefix.1), run(units.len(), &unit.1)],
                None,
            );
            if shaped.width > length(width * 1.4) {
                return (units, shaped.width);
            }
        }
    })
}
/// A paragraph that needs two lines takes two lines: no run moves whole to a new line.
pub(crate) fn assert_two_lines(
    paragraph: gpui::Bounds<gpui::Pixels>,
    text_width: gpui::Pixels,
    line: f32,
) {
    let area = paragraph.size.width;
    assert!(
        text_width > area && text_width < area * 1.9,
        "the text needs two lines: {text_width:?} in {area:?}"
    );
    assert_eq!(
        paragraph.size.height,
        length(line * 2.),
        "the paragraph wraps inside itself"
    );
}
#[gpui::test]
fn cjk_text_after_inline_code_wraps_inside_its_paragraph(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    let a = ThemeAdapter::new(Appearance::Dark);
    let t = &a.scales.typography;
    let (units, width) = two_line_text(
        &mut h.v,
        ("load ", a.font(true, &t.code_sm, false)),
        ("会话缓存", a.font(false, &t.ui_md, false)),
        t.ui_md.size,
        content_width(&a, a.scales.metric.hovercard_max_width),
    );
    h.model(&format!("`load` {units}"), false);
    let documentation = h.v.debug_bounds("hover-documentation").unwrap();
    assert_two_lines(documentation, width, t.ui_md.line);
    h.shutdown();
}
#[gpui::test]
fn a_long_bold_run_wraps_inside_its_paragraph(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    let a = ThemeAdapter::new(Appearance::Dark);
    let t = &a.scales.typography;
    let (units, width) = two_line_text(
        &mut h.v,
        ("Use load ", a.font(false, &t.ui_md, false)),
        ("cached session ", a.font(false, &t.ui_md_strong, false)),
        t.ui_md.size,
        content_width(&a, a.scales.metric.hovercard_max_width),
    );
    h.model(&format!("Use `load` **{}**", units.trim_end()), false);
    let documentation = h.v.debug_bounds("hover-documentation").unwrap();
    assert_two_lines(documentation, width, t.ui_md.line);
    h.shutdown();
}
#[gpui::test]
fn cjk_text_in_a_diagnostic_message_wraps_inside_its_line(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    let a = ThemeAdapter::new(Appearance::Dark);
    let t = &a.scales.typography;
    let (units, width) = two_line_text(
        &mut h.v,
        ("Type 'load' ", a.font(false, &t.ui_md, false)),
        ("会话缓存", a.font(false, &t.ui_md, false)),
        t.ui_md.size,
        content_width(&a, a.scales.metric.hovercard_max_width),
    );
    h.owner.update(&mut h.v, |view, cx| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        let mut entry = diagnostic_entry();
        entry.message = format!("Type 'load' {units}");
        doc.diagnostics.entries = Arc::new(vec![entry]);
        cx.notify();
    });
    h.v.run_until_parked();
    let (key, ticket) = h.pending();
    h.owner.update(&mut h.v, |view, cx| {
        assert!(view.accept_hover_model(key, ticket, parse("Documentation"), cx));
    });
    h.v.run_until_parked();
    let message = h.v.debug_bounds("diagnostic-text-2322-0").unwrap();
    assert_two_lines(message, width, t.ui_md.line);
    h.shutdown();
}
#[gpui::test]
fn the_run_probe_records_the_runs_of_the_painted_paragraph(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    crate::hover::PARAGRAPH_RUNS.with(|last| last.borrow_mut().take());
    h.model("**Strong** and *emphasis*", false);
    let (text, runs) = laid_out_paragraph();
    assert_eq!(text, "Strong and emphasis");
    assert_eq!(
        runs.iter()
            .map(|(len, font)| (*len, font.weight.0, font.style))
            .collect::<Vec<_>>(),
        [
            (6, 600., gpui::FontStyle::Normal),
            (5, 400., gpui::FontStyle::Normal),
            (8, 400., gpui::FontStyle::Italic),
        ]
    );
    h.shutdown();
}
/// The text the last paragraph's element laid out, with the runs it was given.
fn laid_out_paragraph() -> (String, Vec<(usize, gpui::Font)>) {
    crate::hover::PARAGRAPH_RUNS.with(|last| {
        let last = last.borrow();
        let (layout, runs) = last.as_ref().expect("a paragraph was laid out");
        (
            layout.text(),
            runs.iter().map(|run| (run.len, run.font.clone())).collect(),
        )
    })
}
#[gpui::test]
fn code_inside_bold_keeps_the_bold_weight(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    let a = ThemeAdapter::new(Appearance::Dark);
    crate::hover::PARAGRAPH_RUNS.with(|last| last.borrow_mut().take());
    h.model("Use **`load` now**", false);
    let (text, runs) = laid_out_paragraph();
    assert_eq!(text, "Use load now");
    assert_eq!(
        runs.iter()
            .map(|(len, font)| (*len, font.family == a.code_family(), font.weight.0))
            .collect::<Vec<_>>(),
        [(4, false, 400.), (4, true, 600.), (4, false, 600.)]
    );
    h.shutdown();
}
#[gpui::test]
fn a_soft_break_between_bold_words_keeps_them_on_one_line(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    let a = ThemeAdapter::new(Appearance::Dark);
    h.model("**one**\n**two**", false);
    assert_eq!(
        h.v.debug_bounds("hover-documentation").unwrap().size.height,
        length(a.scales.typography.ui_md.line)
    );
    h.shutdown();
}
#[gpui::test]
fn a_right_click_on_a_link_does_not_open_it(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    h.model("[safe](https://example.test)", false);
    let link = h.link("hover-link-0");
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
fn a_link_requires_a_left_press_and_a_left_release(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    h.model(
        "[safe](https://example.test) [other](https://example.test/other)",
        false,
    );
    let link = h.link("hover-link-0");
    let other = h.link("hover-link-3");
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
fn resting_on_the_second_line_of_a_wrapped_link_shows_its_url(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "word other", true);
    h.model(
        &format!(
            "[{}](https://example.test/wrapped)",
            "wrapped label ".repeat(18)
        ),
        false,
    );
    let first = h
        .owner
        .read_with(&h.v, |view, _| view.tooltips.bounds_for("hover-link-0"))
        .unwrap();
    let docs = h.v.debug_bounds("hover-documentation").unwrap();
    assert!(docs.size.height > length(first.height * 2.));
    let second = point(
        docs.left() + length(first.height / 2.),
        length(first.y + first.height * 1.5),
    );
    let key = h
        .owner
        .read_with(&h.v, |view, _| {
            view.tooltips.target_at(second.x.into(), second.y.into())
        })
        .expect("the second line is a link target");
    assert_eq!(
        h.owner
            .read_with(&h.v, |view, _| view.tooltips.content_for(&key)),
        Some(crate::state::tooltip::Content::Text(
            "https://example.test/wrapped".into()
        ))
    );
    h.v.simulate_mouse_move(second, None, Modifiers::default());
    h.v.run_until_parked();
    std::thread::sleep(Duration::from_millis(650));
    h.owner.update(&mut h.v, |view, cx| {
        view.tooltips.tick();
        cx.notify();
    });
    h.v.run_until_parked();
    assert!(h.owner.read_with(&h.v, |view, _| view.tooltips.visible()));
    OPENED_LINKS.with(|links| links.borrow_mut().clear());
    h.v.simulate_click(second, Modifiers::default());
    OPENED_LINKS.with(|links| assert_eq!(*links.borrow(), ["https://example.test/wrapped"]));
    h.shutdown();
}

const JSON_HOVER: &str = r#"{"$schema":"schema.json", "mo|de": "fast"}"#;

#[gpui::test]
fn json_hover_shows_the_schema_description_without_a_language_server(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) =
        crate::json_tests::schema_editor(cx, "config.json", JSON_HOVER);
    let byte = JSON_HOVER.find('|').unwrap();
    owner.update_in(&mut visual, |view, window, cx| {
        let area = view.input.bounds.unwrap().1;
        let bounds = view
            .input_range_bounds(byte..byte + 1, area, window, cx)
            .unwrap();
        let position = bounds.origin + point(bounds.size.width / 2., bounds.size.height / 2.);
        assert!(view.hover_word_at(position, window, cx).is_some());
        view.hover_at(position, window, cx);
        view.diagnostic_hover
            .tick(view.input.epoch.elapsed().as_millis() as u64 + 350, 350, 80);
        view.sync_hover(window, cx);
    });
    assert!(
        crate::json_tests::wait_for_json_ui(&mut visual, |visual| {
            visual.debug_bounds("hover-documentation").is_some()
        }),
        "pointer hover"
    );
    visual.simulate_keystrokes("f1");
    assert!(
        crate::json_tests::wait_for_json_ui(&mut visual, |visual| {
            visual.debug_bounds("hover-documentation").is_some()
        }),
        "caret hover"
    );
    assert_json_hover_description(&owner, &visual);
}

fn assert_json_hover_description(owner: &Entity<Foundation>, visual: &VisualTestContext) {
    owner.read_with(visual, |view, _| {
        let hover = view.hover_documentation.documentation.as_ref().unwrap();
        let model = format!("{:?}", hover.model.blocks);
        assert!(model.contains("execution mode"), "{model}");
        assert!(!model.contains("Plain mode description"), "{model}");
        assert!(model.contains("Deprecated"), "{model}");
    });
}

#[gpui::test]
fn json_hover_on_a_value_shows_its_property_description(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = crate::json_tests::schema_editor(
        cx,
        "config.json",
        r#"{"$schema":"schema.json", "mode": "fa|st"}"#,
    );
    owner.update(&mut visual, |view, cx| assert!(view.show_hover(cx)));
    assert!(crate::json_tests::wait_for_json_ui(&mut visual, |visual| {
        visual.debug_bounds("hover-documentation").is_some()
    }));
    assert_json_hover_description(&owner, &visual);
}

#[gpui::test]
fn a_stale_json_hover_is_dropped(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) =
        crate::json_tests::schema_editor(cx, "config.json", JSON_HOVER);
    owner.update_in(&mut visual, |view, window, cx| {
        assert!(view.show_hover(cx));
        assert!(view.hover_request.is_some());
        let version = view.documents.active().unwrap().version;
        view.replace_text_in_range(None, "d", window, cx);
        assert!(view.documents.active().unwrap().version > version);
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("hover-documentation").is_none());
    owner.read_with(&visual, |view, _| {
        assert!(view.hover_documentation.documentation.is_none())
    });
}
