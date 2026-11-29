use super::BUTTON;
use crate::{
    intentions::PreviewState,
    refactor_test_support::{Workbench, edit_file, with_server},
    state::{
        actions::ActionId,
        diagnostics::Severity,
        intention_bulb::Bulb,
        lsp::tests::Fixture,
        refactor_scenes::RefactorScene,
        scenes::{Step, find, names},
        theme::{Appearance, Theme},
        tooltip::Content,
    },
    theme_adapter::{ThemeAdapter, length},
    tooltip::TooltipHost,
};
use gpui::{BackgroundExecutor, MouseMoveEvent, PlatformInput, TestAppContext};
use serde_json::{Value, json};
use std::{fs, path::Path, time::Duration};

const METHOD: &str = "textDocument/codeAction";
const SCRIPT: &str = r#"
    if method == 'textDocument/didOpen' and os.path.exists(log + '.diagnostic'):
        doc = message['params']['textDocument']
        with open(log + '.diagnostic') as source:
            send(dict(method='textDocument/publishDiagnostics', params=dict(
                uri=doc['uri'], version=doc['version'], diagnostics=json.load(source))))
    if method == 'textDocument/codeAction':
        import time
        kind = 'automatic' if message['params']['context']['triggerKind'] == 2 else 'invoked'
        with open(log + '.' + kind) as source:
            result = json.load(source)
        for attempt in range(800):
            if not os.path.exists(log + '.hold-' + kind):
                break
            time.sleep(0.01)
        send(dict(id=message['id'], result=result))
"#;

fn file(server: &Fixture, name: &str) -> std::path::PathBuf {
    server.log.with_extension(format!("jsonl.{name}"))
}

fn reply(server: &Fixture, kind: &str, actions: Value) {
    fs::write(file(server, kind), actions.to_string()).unwrap();
}

fn requests(server: &Fixture) -> Vec<Value> {
    server
        .messages()
        .into_iter()
        .filter(|frame| frame["method"] == METHOD)
        .collect()
}

fn run(cx: &mut TestAppContext, test: impl FnOnce(&mut Workbench, &Fixture, &BackgroundExecutor)) {
    let clock = cx.executor().clone();
    with_server(cx, SCRIPT, |work, server| {
        let mut source = fs::read_to_string(&server.server).unwrap().replace(
            "capabilities=dict(executeCommandProvider=",
            "capabilities=dict(codeActionProvider=True, executeCommandProvider=",
        );
        // A diagnostic published after Synced can reset the virtual timer.
        // Only the test that requests a diagnostic needs that notification.
        let stock_diagnostic = source
            .find("\n    if method in ('textDocument/didOpen', 'textDocument/didChange'):")
            .unwrap();
        let did_save = source
            .find("\n    if method == 'textDocument/didSave':")
            .unwrap();
        source.replace_range(stock_diagnostic..did_save, "");
        fs::write(&server.server, source).unwrap();
        reply(server, "automatic", json!([available()]));
        reply(server, "invoked", json!([available()]));
        test(work, server, &clock);
    });
}

fn available() -> Value {
    json!({"title": "Convert to named function", "kind": "refactor.rewrite.function.named"})
}

fn synchronized(work: &mut Workbench) {
    work.until("server did not acknowledge the editor version", |work| {
        work.read(|view, _| {
            view.intention_probe_caret().is_some() && view.intention_bulb.task.is_some()
        })
    });
}

fn advance(work: &mut Workbench, clock: &BackgroundExecutor, ms: u64) {
    clock.advance_clock(Duration::from_millis(ms));
    work.settle();
}

fn settled(work: &mut Workbench) {
    work.until("automatic actions did not arrive", |work| {
        work.read(|view, _| {
            view.intention_bulb
                .probe
                .as_ref()
                .is_some_and(|probe| probe.actions.is_some())
        })
    });
}

#[gpui::test]
fn automatic_request_waits_for_exactly_250_ms_of_caret_idle(cx: &mut TestAppContext) {
    run(cx, |work, server, clock| {
        let path = work.write("editor.ts", "const result = 1;\n");
        work.open(&path);
        synchronized(work);
        advance(work, clock, 249);
        assert!(requests(server).is_empty());
        assert!(work.bounds(BUTTON).is_none());
        advance(work, clock, 1);
        settled(work);
        advance(work, clock, 1_000);
        let frames = requests(server);
        assert_eq!(frames.len(), 1);
        let context = &frames[0]["params"]["context"];
        assert_eq!(
            (&context["triggerKind"], &context["only"]),
            (&json!(2), &json!(["quickfix", "refactor"]))
        );
        assert!(work.bounds(BUTTON).is_some());
    });
}

#[gpui::test]
fn caret_movement_cancels_the_timer_and_reprobes_its_new_line(cx: &mut TestAppContext) {
    run(cx, |work, server, clock| {
        let path = work.write("editor.ts", "const a = 1;\nconst b = 2;\n");
        work.open(&path);
        synchronized(work);
        advance(work, clock, 200);
        work.keys("down");
        advance(work, clock, 249);
        assert!(requests(server).is_empty());
        advance(work, clock, 1);
        settled(work);
        assert_eq!(requests(server)[0]["params"]["range"]["start"]["line"], 1);
        assert!(work.bounds(BUTTON).is_some());

        work.keys("up");
        assert!(work.bounds(BUTTON).is_none());
        advance(work, clock, 250);
        settled(work);
        let frames = requests(server);
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[1]["params"]["range"]["start"]["line"], 0);
    });
}

#[gpui::test]
fn empty_and_disabled_actions_leave_no_bulb(cx: &mut TestAppContext) {
    run(cx, |work, server, clock| {
        let path = work.write("editor.ts", "const a = 1;\nconst b = 2;\n");
        reply(server, "automatic", json!([]));
        work.open(&path);
        synchronized(work);
        advance(work, clock, 250);
        settled(work);
        assert!(work.bounds(BUTTON).is_none());

        let mut disabled = available();
        disabled["disabled"] = json!({"reason": "No selection"});
        reply(server, "automatic", json!([disabled]));
        work.keys("down");
        advance(work, clock, 250);
        settled(work);
        assert!(work.bounds(BUTTON).is_none());
        assert_eq!(requests(server).len(), 2);
    });
}

#[gpui::test]
fn color_follows_the_action_and_its_diagnostic(cx: &mut TestAppContext) {
    run(cx, |work, server, clock| {
        let path = work.write("editor.ts", "const value = bad;\n");
        let diagnostic = json!({
            "range": {"start": {"line": 0, "character": 14}, "end": {"line": 0, "character": 17}},
            "severity": 2, "message": "Unknown variable", "code": 2304
        });
        reply(server, "diagnostic", json!([diagnostic.clone()]));
        work.open(&path);
        synchronized(work);
        work.until("diagnostic did not arrive", |work| {
            work.read(|view, _| {
                view.documents
                    .active()
                    .unwrap()
                    .diagnostics
                    .entries
                    .iter()
                    .any(|d| d.severity == Severity::Warning)
            })
        });
        synchronized(work);
        advance(work, clock, 250);
        settled(work);
        assert!(work.read(|view, _| view.intention_bulb_kind() == Some(Bulb::Available)));

        reply(
            server,
            "automatic",
            json!([{"title":"Fix name", "kind":"quickfix"}]),
        );
        work.keys("right");
        advance(work, clock, 250);
        settled(work);
        assert!(work.read(|view, _| view.intention_bulb_kind() == Some(Bulb::Error)));
        assert_eq!(
            requests(server)[1]["params"]["context"]["diagnostics"],
            json!([diagnostic])
        );

        let mut hint = diagnostic;
        hint["severity"] = json!(4);
        reply(
            server,
            "automatic",
            json!([{
                "title":"Add annotation", "kind":"quickfix", "diagnostics":[hint]
            }]),
        );
        work.keys("right");
        advance(work, clock, 250);
        settled(work);
        assert!(work.read(|view, _| view.intention_bulb_kind() == Some(Bulb::Available)));
    });
}

fn placement(work: &mut Workbench, clamped: bool) {
    let actual = work.bounds(BUTTON).unwrap();
    work.update(|view, window, cx| {
        let a = cx.global::<ThemeAdapter>();
        let doc = view.documents.active().unwrap();
        let buffer = doc.buffer.as_ref().unwrap();
        let line = buffer.byte_to_line(doc.selections.selections[0].head);
        let end = buffer.line_to_byte(line + 1) - 1;
        let (glyph, area) = view.caret_anchor_rect(end, window, cx).unwrap();
        let code = &a.scales.typography.code_md;
        let text = window.text_system();
        let font = text.resolve_font(&a.font(true, code, false));
        let cell = text.layout_width(font, length(code.size), '0').as_f32();
        let gutter = view.gutter_lanes(Some(doc), buffer.line_count(), cell, a);
        assert!(actual.left().as_f32() >= area.x + gutter.width);
        assert!((actual.top().as_f32() - glyph.y).abs() <= 0.5);
        let right = area.x + area.width - a.scales.metric.scrollbar_width - a.scales.space.step_1;
        if clamped {
            assert!(glyph.x > right);
            assert!((actual.right().as_f32() - right).abs() <= 0.5);
        } else {
            let gap = text.ch_advance(font, length(code.size)).unwrap().as_f32();
            assert!((actual.left().as_f32() - glyph.x - gap).abs() <= 0.5);
        }
    });
}

#[gpui::test]
fn short_and_clamped_lines_stay_inside_the_live_text_area(cx: &mut TestAppContext) {
    run(cx, |work, server, clock| {
        let path = work.write("editor.ts", format!("short\n{}\n", "long ".repeat(100)));
        work.open(&path);
        synchronized(work);
        advance(work, clock, 250);
        settled(work);
        placement(work, false);
        work.keys("down");
        advance(work, clock, 250);
        settled(work);
        placement(work, true);
        assert_eq!(requests(server).len(), 2);
    });
}

#[gpui::test]
fn typing_composition_popups_and_read_only_documents_hide_the_bulb(cx: &mut TestAppContext) {
    run(cx, |work, server, clock| {
        let path = work.write("editor.ts", "const value = 1;\n");
        let id = work.open(&path);
        synchronized(work);
        advance(work, clock, 250);
        settled(work);
        assert!(work.bounds(BUTTON).is_some());
        work.keys("x");
        assert!(work.bounds(BUTTON).is_none());
        synchronized(work);
        advance(work, clock, 249);
        assert!(work.bounds(BUTTON).is_none());
        advance(work, clock, 1);
        settled(work);
        assert!(work.bounds(BUTTON).is_some());

        work.mark("tiếng");
        advance(work, clock, 500);
        assert!(work.bounds(BUTTON).is_none());
        assert_eq!(requests(server).len(), 2);
        work.update(|view, _, cx| {
            view.clear_composition();
            cx.notify();
        });
        advance(work, clock, 250);
        settled(work);
        assert!(work.bounds(BUTTON).is_some());

        work.keys("cmd-p");
        assert!(work.read(|view, _| view.popup.is_some()));
        assert!(work.bounds(BUTTON).is_none());
        advance(work, clock, 500);
        assert_eq!(requests(server).len(), 3);
        work.keys("escape");
        assert!(work.bounds(BUTTON).is_some());
        work.update(|view, _, cx| {
            view.documents.get_mut(id).unwrap().read_only_reason = Some("Read only".into());
            cx.notify();
        });
        advance(work, clock, 500);
        assert!(work.bounds(BUTTON).is_none());
        assert_eq!(requests(server).len(), 3);
    });
}

#[gpui::test]
fn scrolling_past_the_anchor_hides_it_and_returning_reuses_the_probe(cx: &mut TestAppContext) {
    run(cx, |work, server, clock| {
        let path = work.write(
            "editor.ts",
            format!("short\n{}\n{}", "long ".repeat(100), "line\n".repeat(200)),
        );
        work.open(&path);
        synchronized(work);
        advance(work, clock, 250);
        settled(work);
        assert!(work.bounds(BUTTON).is_some());
        for (x, y) in [(500., 0.), (0., 1200.)] {
            work.update(|view, _, cx| view.scroll_editor(x, y, cx));
            work.settle();
            assert!(work.bounds(BUTTON).is_none(), "scroll {x}, {y}");
            work.update(|view, _, cx| view.scroll_editor(0., 0., cx));
            work.settle();
            assert!(work.bounds(BUTTON).is_some());
        }
        assert_eq!(requests(server).len(), 1);
    });
}

#[gpui::test]
fn a_probe_reply_for_an_old_version_is_cancelled_and_cannot_show_the_bulb(cx: &mut TestAppContext) {
    run(cx, |work, server, clock| {
        let path = work.write("editor.ts", "const result = 1;\n");
        let hold = file(server, "hold-automatic");
        fs::write(&hold, "").unwrap();
        work.open(&path);
        synchronized(work);
        advance(work, clock, 250);
        work.until("first probe missing", |_| !requests(server).is_empty());
        let request_id = requests(server)[0]["id"].clone();
        work.keys("x");
        assert!(work.bounds(BUTTON).is_none());
        fs::remove_file(hold).unwrap();
        work.until("obsolete probe was not cancelled on the wire", |_| {
            server.messages().iter().any(|frame| {
                frame["method"] == "$/cancelRequest" && frame["params"]["id"] == request_id
            })
        });
        synchronized(work);
        assert!(work.bounds(BUTTON).is_none());
        reply(server, "automatic", json!([]));
        advance(work, clock, 250);
        settled(work);
        assert_eq!(requests(server).len(), 2);
        assert!(work.bounds(BUTTON).is_none());
    });
}

#[gpui::test]
fn clicking_the_bulb_opens_cached_actions_anchored_at_the_button(cx: &mut TestAppContext) {
    run(cx, |work, server, clock| {
        let path = work.write("editor.ts", "const value = 1;\n");
        work.open(&path);
        work.update(|view, _, cx| {
            view.tooltips = TooltipHost::new(0.);
            cx.notify();
        });
        synchronized(work);
        advance(work, clock, 250);
        settled(work);
        let actual = work.bounds(BUTTON).unwrap();
        work.update(|_, window, cx| {
            window.defer(cx, move |window, cx| {
                window.dispatch_event(
                    PlatformInput::MouseMove(MouseMoveEvent {
                        position: actual.center(),
                        ..Default::default()
                    }),
                    cx,
                );
            });
        });
        work.settle();
        assert!(work.read(|view, _| view.tooltip_visible()));
        let hold = file(server, "hold-invoked");
        fs::write(&hold, "").unwrap();
        reply(
            server,
            "invoked",
            json!([{"title": "Refreshed", "kind": "refactor.rewrite.arrow"}]),
        );
        work.click(BUTTON);
        assert!(work.bounds(BUTTON).is_none());
        assert!(!work.read(|view, _| view.tooltip_visible()));
        assert!(work.bounds("intentions-popup").is_some());
        work.update(|view, window, cx| {
            let a = cx.global::<ThemeAdapter>();
            let anchor = view
                .render_intentions(a, window, cx)
                .unwrap()
                .completion
                .unwrap()
                .anchor;
            assert!((anchor.x - actual.left().as_f32()).abs() <= 0.5);
            assert!((anchor.y - actual.top().as_f32()).abs() <= 0.5);
            let list = &view.intentions.as_ref().unwrap().list;
            assert_eq!(list.selected().unwrap().title, "Convert to named function");
        });
        work.until("click did not invoke fresh context actions", |_| {
            requests(server).len() == 2
        });
        let frame = &requests(server)[1];
        assert_eq!(frame["params"]["context"]["triggerKind"], 1);
        assert!(frame["params"]["context"].get("only").is_none());
        fs::remove_file(hold).unwrap();
        work.until("invoked actions did not refresh the caret cache", |work| {
            work.read(|view, _| {
                view.intentions_target()
                    .and_then(|target| view.cached_intentions(&target))
                    .is_some_and(|actions| actions[0].title == "Refreshed")
            })
        });
    });
}

fn quick_fix(path: &Path, title: &str, replacement: &str) -> Value {
    json!({"title": title, "kind": "quickfix", "edit": {
        "documentChanges": [edit_file(path, 5, replacement, None)]
    }})
}

#[gpui::test]
fn invoked_refresh_keeps_row_twos_identity_and_enter_applies_that_action(cx: &mut TestAppContext) {
    run(cx, |work, server, clock| {
        let path = work.write("editor.ts", "const value = 1;\n");
        let first = quick_fix(&path, "First", "FIRST");
        let selected = quick_fix(&path, "Chosen", "let");
        let additional = quick_fix(&path, "Additional", "WRONG");
        reply(
            server,
            "automatic",
            json!([first.clone(), selected.clone()]),
        );
        reply(server, "invoked", json!([additional, first, selected]));
        let id = work.open(&path);
        synchronized(work);
        advance(work, clock, 250);
        settled(work);
        let hold = file(server, "hold-invoked");
        fs::write(&hold, "").unwrap();
        work.keys("alt-enter");
        work.keys("down");
        assert!(work.read(|view, _| {
            view.intentions
                .as_ref()
                .unwrap()
                .list
                .selected()
                .unwrap()
                .title
                == "Chosen"
        }));
        work.keys("enter");
        assert_eq!(work.text(id), "const value = 1;\n");
        fs::remove_file(hold).unwrap();
        work.until("invoked refresh did not select a preview", |work| {
            work.read(|view, _| {
                matches!(
                    view.intentions.as_ref().unwrap().preview,
                    PreviewState::Loading
                )
            })
        });
        assert_eq!(requests(server)[1]["params"]["context"]["triggerKind"], 1);
        work.keys("enter");
        advance(work, clock, 120);
        work.until("selected edit did not apply", |work| {
            work.text(id) != "const value = 1;\n"
        });
        assert_eq!(work.text(id), "let value = 1;\n");
    });
}

#[gpui::test]
fn invoked_refresh_that_loses_the_selection_leaves_enter_inert(cx: &mut TestAppContext) {
    run(cx, |work, server, clock| {
        let path = work.write("editor.ts", "const value = 1;\n");
        let first = quick_fix(&path, "First", "FIRST");
        reply(
            server,
            "automatic",
            json!([first.clone(), quick_fix(&path, "Chosen", "let")]),
        );
        reply(
            server,
            "invoked",
            json!([first, quick_fix(&path, "Additional", "WRONG")]),
        );
        let id = work.open(&path);
        synchronized(work);
        advance(work, clock, 250);
        settled(work);
        let hold = file(server, "hold-invoked");
        fs::write(&hold, "").unwrap();
        work.keys("alt-enter");
        work.keys("down");
        assert!(work.read(|view, _| {
            view.intentions
                .as_ref()
                .unwrap()
                .list
                .selected()
                .unwrap()
                .title
                == "Chosen"
        }));
        fs::remove_file(hold).unwrap();
        work.until("refresh did not clear the vanished action", |work| {
            work.read(|view, _| view.intentions.as_ref().unwrap().list.selected().is_none())
        });
        work.keys("enter");
        advance(work, clock, 250);
        assert_eq!(work.text(id), "const value = 1;\n");
        assert!(work.bounds("intentions-popup").is_some());
    });
}

#[gpui::test]
fn a_minute_of_steady_typing_sends_no_automatic_requests_until_idle(cx: &mut TestAppContext) {
    run(cx, |work, server, clock| {
        let path = work.write("editor.ts", "const value = 1;\n");
        work.open(&path);
        synchronized(work);
        for _ in 0..300 {
            work.keys("x");
            advance(work, clock, 200);
        }
        assert!(requests(server).is_empty());
        synchronized(work);
        advance(work, clock, 250);
        settled(work);
        assert_eq!(requests(server).len(), 1);
    });
}

#[gpui::test]
fn all_three_bulb_scenes_render_with_their_color_tokens_in_both_themes(cx: &mut TestAppContext) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ts-sample");
    let clock = cx.executor().clone();
    for appearance in [Appearance::Dark, Appearance::Light] {
        for (name, scene, token, clamped) in [
            (
                "intention-bulb",
                RefactorScene::IntentionBulb,
                "intention.bulb",
                false,
            ),
            (
                "intention-bulb-error",
                RefactorScene::IntentionBulbError,
                "intention.bulb-error",
                false,
            ),
            (
                "intention-bulb-clamped",
                RefactorScene::IntentionBulbClamped,
                "intention.bulb",
                true,
            ),
        ] {
            let mut work = Workbench::new(&root, cx);
            work.update(|view, window, cx| {
                cx.set_global(ThemeAdapter::new(appearance));
                view.arrange_refactor_scene(scene, window, cx);
            });
            assert_eq!(
                find(name).unwrap().steps,
                &[Step::ShowShell, Step::Refactor(scene)]
            );
            work.until(name, |work| {
                clock.advance_clock(Duration::from_millis(10));
                work.read(|view, _| view.refactor_scene_ready(scene))
            });
            placement(&mut work, clamped);
            work.read(|view, cx| {
                let colors = &cx.global::<ThemeAdapter>().theme.color;
                let registered = colors
                    .entries()
                    .into_iter()
                    .find(|(name, _)| *name == token)
                    .unwrap()
                    .1;
                assert_eq!(
                    view.intention_bulb_kind().unwrap().color(colors),
                    registered
                );
                assert_eq!(
                    view.tooltips.content_for(BUTTON),
                    Some(Content::Action(ActionId::ShowContextActions)),
                );
            });
        }
    }
}

#[test]
fn bulb_scene_and_color_keys_are_present_in_the_registries() {
    let scenes = names()
        .into_iter()
        .filter(|name| name.starts_with("intention-bulb"))
        .collect::<Vec<_>>();
    for appearance in [Appearance::Dark, Appearance::Light] {
        let colors = Theme::load(appearance).unwrap().color;
        let keys = colors
            .entries()
            .into_iter()
            .map(|(name, _)| name)
            .filter(|name| name.starts_with("intention.bulb"))
            .collect::<Vec<_>>();
        assert_eq!(
            (scenes.as_slice(), keys.as_slice()),
            (
                [
                    "intention-bulb",
                    "intention-bulb-error",
                    "intention-bulb-clamped"
                ]
                .as_slice(),
                ["intention.bulb", "intention.bulb-error"].as_slice(),
            ),
        );
    }
}

#[gpui::test]
fn a_local_syntax_publish_keeps_the_original_probe_deadline(cx: &mut TestAppContext) {
    run(cx, |work, server, clock| {
        reply(
            server,
            "automatic",
            json!([{"title": "Fix syntax", "kind": "quickfix"}]),
        );
        let path = work.write("editor.ts", "foo(");
        let id = work.open(&path);
        synchronized(work);

        advance(work, clock, 200);
        work.keys("right");
        advance(work, clock, 100);
        assert!(work.read(|view, _| {
            view.documents
                .get(id)
                .unwrap()
                .diagnostics
                .entries
                .iter()
                .any(|row| row.server == crate::state::analysis::SYNTAX_SERVER)
        }));
        advance(work, clock, 149);
        assert!(requests(server).is_empty());
        advance(work, clock, 1);
        settled(work);

        assert_eq!(requests(server).len(), 1);
        assert!(work.read(|view, _| view.intention_bulb_kind() == Some(Bulb::Error)));
    });
}
