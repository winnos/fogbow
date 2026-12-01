use crate::{
    refactor_test_support::{Workbench, with_server},
    state::{
        analysis::Level,
        documents::DocumentId,
        lsp::{Command, tests::Fixture},
    },
};
use gpui::TestAppContext;
use serde_json::Value;
use std::{
    fs,
    time::{Duration, Instant},
};
use tempest_text::{EditCommand, EditKind};

const SOURCE: &str = "const value = fnCall(1, 2);\n";
const HINT: &str = "textDocument/inlayHint";
const USAGE: &str = "textDocument/documentHighlight";
const BULB: &str = "textDocument/codeAction";
const SYMBOLS: &str = "textDocument/documentSymbol";
const COMPLETION: &str = "textDocument/completion";
const SIGNATURE: &str = "textDocument/signatureHelp";
const HOVER: &str = "textDocument/hover";
const OPEN: &str = "textDocument/didOpen";
const CHANGE: &str = "textDocument/didChange";
const SAVE: &str = "textDocument/didSave";
const CLOSE: &str = "textDocument/didClose";
const CONFIGURE: &str = "workspace/didChangeConfiguration";
const PER_FILE: [&str; 3] = [HINT, USAGE, BULB];

const SCRIPT: &str = r#"
    span = dict(start=dict(line=0, character=6), end=dict(line=0, character=11))
    replies = {
        'textDocument/inlayHint': [dict(position=dict(line=0, character=20), label='arg:', kind=2)],
        'textDocument/documentHighlight': [dict(range=span, kind=2)],
        'textDocument/codeAction': [dict(title='Convert to named function', kind='refactor.rewrite.function.named')],
        'textDocument/completion': [dict(label='xyzValue')],
        'textDocument/signatureHelp': dict(signatures=[dict(label='fnCall(a: number, b: number)',
            parameters=[dict(label='a: number'), dict(label='b: number')])], activeParameter=0),
        'textDocument/hover': dict(contents=dict(kind='plaintext', value='value: number')),
        'textDocument/documentSymbol': [dict(name='value', kind=13, range=span, selectionRange=span)],
    }
    if method in replies:
        send(dict(id=message['id'], result=replies[method]))
    if method == 'textDocument/definition':
        send(dict(id=message['id'], result=dict(uri=message['params']['textDocument']['uri'], range=span)))
    if method == 'textDocument/formatting':
        keyword = dict(start=dict(line=0, character=0), end=dict(line=0, character=5))
        send(dict(id=message['id'], result=[dict(range=keyword, newText='let')]))
    if method == 'textDocument/didSave' and os.path.exists(log + '.refresh'):
        os.unlink(log + '.refresh')
        send(dict(id='refresh-hints', method='workspace/inlayHint/refresh'))
"#;

fn fixture(cx: &mut TestAppContext, test: impl FnOnce(&mut Workbench, &Fixture)) {
    with_server(cx, SCRIPT, |work, server| {
        let source = fs::read_to_string(&server.server)
            .unwrap()
            .replace(
                "capabilities=dict(executeCommandProvider=",
                "capabilities=dict(inlayHintProvider=True, documentHighlightProvider=True, \
                 codeActionProvider=True, documentSymbolProvider=True, definitionProvider=True, \
                 documentFormattingProvider=True, hoverProvider=True, \
                 completionProvider=dict(triggerCharacters=['.']), \
                 signatureHelpProvider=dict(triggerCharacters=['(', ',']), executeCommandProvider=",
            )
            .replace(
                "    if method in ('textDocument/didOpen', 'textDocument/didChange'):",
                "    if False:",
            );
        fs::write(&server.server, source).unwrap();
        work.update(|view, window, cx| {
            window.activate_window();
            view.focus_editor(window, cx);
            view.settings.project_errors = false;
            cx.notify();
        });
        test(work, server);
    });
}

fn draw(work: &mut Workbench) {
    work.visual.update(|window, app| {
        window.refresh();
        window.draw(app).clear(app);
    });
    work.settle();
}

fn tick(work: &mut Workbench) {
    draw(work);
    work.visual.executor().advance_clock(Duration::from_secs(1));
    draw(work);
}

fn draw_until(work: &mut Workbench, message: &str, ready: impl Fn(&Workbench) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        draw(work);
        if ready(work) {
            return;
        }
        assert!(Instant::now() < deadline, "{message}");
        std::thread::yield_now();
    }
}

fn synchronized(work: &mut Workbench) {
    work.until(
        "the server did not acknowledge the active version",
        |work| {
            work.read(|view, _| {
                let doc = view.documents.active().unwrap();
                view.language_server_ready()
                    && doc
                        .key()
                        .zip(view.lsp_status.server)
                        .and_then(|(key, server)| view.lsp_versions.get(&(server, key.clone())))
                        .is_some_and(|(version, _)| *version == doc.version)
            })
        },
    );
    draw(work);
}

fn open(work: &mut Workbench, name: &str) -> DocumentId {
    let path = work.write(name, SOURCE);
    let id = work.open(&path);
    synchronized(work);
    id
}

fn set_level(work: &mut Workbench, level: Level) {
    work.update(|view, _, cx| view.set_highlighting_level(level, cx));
    draw(work);
}

fn power_save(work: &mut Workbench, on: bool) {
    work.update(|view, _, cx| view.set_power_save(on, cx));
    draw(work);
}

fn go_to(work: &mut Workbench, at: usize) {
    work.update(|view, _, cx| view.select_at(at, false, false, cx));
    draw(work);
}

fn type_text(work: &mut Workbench, text: &str) {
    work.visual.simulate_input(text);
    draw(work);
}

fn requests(server: &Fixture, from: usize, name: &str, method: &str) -> Vec<Value> {
    server
        .messages()
        .into_iter()
        .skip(from)
        .filter(|frame| {
            frame["method"] == method
                && frame["params"]["textDocument"]["uri"]
                    .as_str()
                    .is_some_and(|uri| uri.ends_with(&format!("/{name}")))
        })
        .collect()
}

fn wait_for(work: &mut Workbench, server: &Fixture, from: usize, name: &str, method: &str) {
    work.until(&format!("{name} did not send {method}"), |_| {
        !requests(server, from, name, method).is_empty()
    });
}

fn drain(work: &mut Workbench, server: &Fixture) {
    let count = || {
        server
            .messages()
            .iter()
            .filter(|frame| frame["method"] == CONFIGURE)
            .count()
    };
    let before = count();
    work.update(|view, _, _| {
        let preferences = crate::state::inlay_hints::preferences(&view.settings, true);
        view.lsp_session
            .as_ref()
            .unwrap()
            .send(Command::Configure(preferences.unwrap_or_default()));
    });
    work.until("the fake server did not receive the drain frame", |_| {
        count() > before
    });
}

fn assert_absent(server: &Fixture, from: usize, name: &str, methods: &[&str]) {
    for method in methods {
        let found = requests(server, from, name, method);
        assert!(
            found.is_empty(),
            "{name} sent {method} while gated: {found:?}"
        );
    }
}

fn wait_passive(work: &mut Workbench, server: &Fixture, from: usize, name: &str) {
    tick(work);
    for method in PER_FILE {
        wait_for(work, server, from, name, method);
    }
    assert_eq!(
        requests(server, from, name, BULB)[0]["params"]["context"]["triggerKind"],
        2
    );
}

fn warm_outline(work: &mut Workbench) {
    work.until("outline did not arrive", |work| {
        work.read(|view, _| view.active_outline().1.is_some())
    });
}

fn point_at_value(work: &mut Workbench) {
    work.update(|view, window, cx| {
        let area = view.input.bounds.unwrap().1;
        let position = view
            .input_range_bounds(7..8, area, window, cx)
            .unwrap()
            .center();
        assert!(view.hover_word_at(position, window, cx).is_some());
        view.hover_at(position, window, cx);
        let motion = &cx
            .global::<crate::theme_adapter::ThemeAdapter>()
            .scales
            .motion;
        let delay = motion.hover_card_delay_ms as u64;
        view.diagnostic_hover.tick(
            view.input.epoch.elapsed().as_millis() as u64 + delay,
            delay,
            motion.hover_ms as u64,
        );
        view.sync_hover(window, cx);
        cx.notify();
    });
    draw(work);
}

fn assert_level_blocks_requests(work: &mut Workbench, server: &Fixture, level: Level) -> usize {
    open(work, "gated.ts");
    go_to(work, 7);
    wait_passive(work, server, 0, "gated.ts");
    let from = server.messages().len();
    set_level(work, level);
    go_to(work, 16);
    work.update(|view, _, cx| view.edit(EditCommand::Insert("x"), EditKind::Isolated, cx));
    synchronized(work);
    tick(work);
    drain(work, server);
    assert_absent(server, from, "gated.ts", &PER_FILE);
    from
}

#[gpui::test]
fn syntax_only_sends_no_inlay_hint_highlight_or_automatic_code_action_request_for_that_file(
    cx: &mut TestAppContext,
) {
    fixture(cx, |work, server| {
        assert_level_blocks_requests(work, server, Level::Syntax);
    });
}

#[gpui::test]
fn a_second_file_at_all_problems_is_still_served(cx: &mut TestAppContext) {
    fixture(cx, |work, server| {
        let from = assert_level_blocks_requests(work, server, Level::Syntax);
        open(work, "other.ts");
        go_to(work, 7);
        wait_passive(work, server, 0, "other.ts");
        assert_absent(server, from, "gated.ts", &PER_FILE);
    });
}

#[gpui::test]
fn none_sends_none_of_them_either(cx: &mut TestAppContext) {
    fixture(cx, |work, server| {
        assert_level_blocks_requests(work, server, Level::None);
    });
}

#[gpui::test]
fn power_save_sends_no_passive_request_for_any_file(cx: &mut TestAppContext) {
    fixture(cx, |work, server| {
        for name in ["first.ts", "second.ts"] {
            open(work, name);
            warm_outline(work);
            wait_for(work, server, 0, name, HINT);
        }
        power_save(work, true);
        drain(work, server);
        for name in ["first.ts", "second.ts"] {
            work.open(&work.root.join(name));
            draw(work);
            let from = server.messages().len();
            go_to(work, SOURCE.len());
            type_text(work, "x.f(");
            synchronized(work);
            go_to(work, 7);
            point_at_value(work);
            tick(work);
            drain(work, server);
            let frames = server.messages();
            let methods = frames[from..]
                .iter()
                .filter_map(|frame| frame["method"].as_str())
                .collect::<Vec<_>>();
            let (last, activity) = methods.split_last().unwrap();
            assert_eq!(*last, CONFIGURE);
            assert!(!activity.is_empty());
            assert!(
                activity.iter().all(|method| *method == CHANGE),
                "{methods:?}"
            );
        }
    });
}

#[gpui::test]
fn power_save_keeps_go_to_definition_manual_completion_reformat_and_context_actions(
    cx: &mut TestAppContext,
) {
    fixture(cx, |work, server| {
        power_save(work, true);
        let id = open(work, "explicit.ts");
        go_to(work, 7);
        work.keys("f12");
        wait_for(work, server, 0, "explicit.ts", "textDocument/definition");
        work.until("definition did not move the caret", |work| {
            work.read(|view, _| view.documents.active().unwrap().selections.selections[0].head == 6)
        });
        go_to(work, SOURCE.len());
        work.keys("ctrl-space");
        wait_for(work, server, 0, "explicit.ts", COMPLETION);
        draw_until(work, "manual completion did not open", |work| {
            work.read(|view, _| {
                view.documents
                    .active()
                    .unwrap()
                    .completion
                    .showing
                    .is_some()
            })
        });
        work.keys("escape alt-cmd-l");
        wait_for(work, server, 0, "explicit.ts", "textDocument/formatting");
        work.until("reformat did not apply the server edit", |work| {
            work.text(id).starts_with("let ")
        });
        work.keys("alt-enter");
        wait_for(work, server, 0, "explicit.ts", BULB);
        assert_eq!(
            requests(server, 0, "explicit.ts", BULB)[0]["params"]["context"]["triggerKind"],
            1
        );
    });
}

#[gpui::test]
fn power_save_keeps_parameter_info_quick_documentation_and_file_structure(cx: &mut TestAppContext) {
    fixture(cx, |work, server| {
        power_save(work, true);
        open(work, "explicit.ts");
        warm_outline(work);
        go_to(work, 20);
        work.keys("cmd-shift-space");
        wait_for(work, server, 0, "explicit.ts", SIGNATURE);
        work.until("explicit signature did not open", |work| {
            work.read(|view, _| view.signature.showing.is_some())
        });
        work.keys("escape");
        go_to(work, 7);
        work.keys("f1");
        wait_for(work, server, 0, "explicit.ts", HOVER);
        work.keys("escape");
        let from = server.messages().len();
        work.keys("cmd-shift-o");
        wait_for(work, server, from, "explicit.ts", SYMBOLS);
        work.until("File Structure did not open", |work| {
            work.read(|view, _| view.symbol_picker_results().is_some())
        });
    });
}

#[gpui::test]
fn typing_in_power_save_opens_no_completion_popup(cx: &mut TestAppContext) {
    fixture(cx, |work, server| {
        power_save(work, true);
        let id = open(work, "completion.ts");
        go_to(work, SOURCE.len());
        type_text(work, "x");
        assert!(work.text(id).ends_with('x'));
        tick(work);
        drain(work, server);
        assert_absent(server, 0, "completion.ts", &[COMPLETION]);
        assert!(work.read(|view, _| {
            view.documents
                .active()
                .unwrap()
                .completion
                .showing
                .is_none()
        }));
    });
}

#[gpui::test]
fn a_manually_opened_signature_popup_keeps_updating_in_power_save(cx: &mut TestAppContext) {
    fixture(cx, |work, server| {
        power_save(work, true);
        open(work, "signature.ts");
        go_to(work, 20);
        work.keys("cmd-shift-space");
        work.until("manual signature did not open", |work| {
            work.read(|view, _| view.signature.showing.is_some())
        });
        let from = server.messages().len();
        go_to(work, 21);
        wait_for(work, server, from, "signature.ts", SIGNATURE);
        assert_eq!(
            requests(server, from, "signature.ts", SIGNATURE)[0]["params"]["context"]["isRetrigger"],
            true
        );
    });
}

#[gpui::test]
fn the_outline_refreshes_on_save_in_power_save_but_not_on_edit(cx: &mut TestAppContext) {
    fixture(cx, |work, server| {
        let id = open(work, "outline.ts");
        warm_outline(work);
        go_to(work, SOURCE.len());
        type_text(work, "x");
        synchronized(work);
        power_save(work, true);
        let from = server.messages().len();
        tick(work);
        drain(work, server);
        assert_absent(server, from, "outline.ts", &[SYMBOLS]);
        work.update(|view, _, cx| view.save_document(id, cx));
        wait_for(work, server, from, "outline.ts", SAVE);
        tick(work);
        wait_for(work, server, from, "outline.ts", SYMBOLS);
        work.until("saved outline did not replace the old one", |work| {
            work.read(|view, _| {
                view.active_outline().1.is_some_and(|outline| {
                    outline.version == view.documents.active().unwrap().version
                })
            })
        });
    });
}

#[gpui::test]
fn switching_back_to_all_problems_requests_hints_and_usages_again(cx: &mut TestAppContext) {
    fixture(cx, |work, server| {
        open(work, "resume.ts");
        go_to(work, 7);
        wait_passive(work, server, 0, "resume.ts");
        set_level(work, Level::Syntax);
        let from = server.messages().len();
        set_level(work, Level::All);
        tick(work);
        for method in [HINT, USAGE] {
            wait_for(work, server, from, "resume.ts", method);
        }
        assert_absent(server, from, "resume.ts", &[OPEN]);
    });
}

#[gpui::test]
fn painted_hints_and_usage_marks_are_cleared_when_a_file_is_gated(cx: &mut TestAppContext) {
    fixture(cx, |work, server| {
        let id = open(work, "paint.ts");
        go_to(work, 7);
        wait_passive(work, server, 0, "paint.ts");
        let marks = |work: &Workbench| {
            work.read(|view, _| {
                let doc = view.documents.get(id).unwrap();
                (
                    doc.inlay_hints.snapshot().on_row(0..=usize::MAX).len(),
                    doc.usages.ranges.len(),
                )
            })
        };
        work.until("hints and usage marks were not adopted", |work| {
            marks(work) == (1, 1)
        });
        work.until("the bulb did not adopt the automatic actions", |work| {
            work.read(|view, _| {
                view.intentions_target()
                    .and_then(|target| view.cached_intentions(&target))
                    .is_some_and(|actions| !actions.is_empty())
            })
        });
        draw(work);
        assert!(work.bounds("intention-bulb").is_some());
        set_level(work, Level::Syntax);
        assert_eq!(marks(work), (0, 0));
        assert!(work.bounds("intention-bulb").is_none());
    });
}

#[gpui::test]
fn a_server_hint_refresh_is_ignored_for_a_gated_file(cx: &mut TestAppContext) {
    fixture(cx, |work, server| {
        open(work, "allowed.ts");
        wait_for(work, server, 0, "allowed.ts", HINT);
        work.until("the allowed file's hints did not settle", |work| {
            work.read(|view, _| view.inlay_hints_settled())
        });
        let id = open(work, "refresh.ts");
        go_to(work, 7);
        wait_passive(work, server, 0, "refresh.ts");
        set_level(work, Level::Syntax);
        let from = server.messages().len();
        fs::write(server.log.with_extension("jsonl.refresh"), "").unwrap();
        work.update(|view, _, cx| view.language_server_saved(id, cx));
        work.until("the client did not reply to the hint refresh", |_| {
            server
                .messages()
                .iter()
                .any(|frame| frame["id"] == "refresh-hints")
        });
        tick(work);
        drain(work, server);
        assert_absent(server, from, "refresh.ts", &[HINT]);
        work.open(&work.root.join("allowed.ts"));
        draw(work);
        wait_for(work, server, from, "allowed.ts", HINT);
    });
}

#[gpui::test]
fn document_sync_is_sent_at_every_level(cx: &mut TestAppContext) {
    fixture(cx, |work, server| {
        for (name, level) in [
            ("all.ts", Level::All),
            ("syntax.ts", Level::Syntax),
            ("none.ts", Level::None),
        ] {
            let id = open(work, name);
            set_level(work, level);
            work.update(|view, _, cx| view.close_document(id, cx));
            wait_for(work, server, 0, name, CLOSE);
            let from = server.messages().len();
            work.open(&work.root.join(name));
            synchronized(work);
            assert_eq!(work.read(|view, _| view.highlighting_level()), Some(level));
            go_to(work, SOURCE.len());
            type_text(work, "x");
            synchronized(work);
            let id = work.read(|view, _| {
                let reopened = view.documents.active.unwrap();
                assert_ne!(id, reopened);
                reopened
            });
            work.update(|view, _, cx| view.save_document(id, cx));
            work.until("save did not finish", |work| {
                work.read(|view, _| {
                    view.documents
                        .active()
                        .is_some_and(|doc| !doc.dirty && doc.file.is_some())
                })
            });
            work.update(|view, _, cx| view.close_document(id, cx));
            for method in [OPEN, CHANGE, SAVE, CLOSE] {
                wait_for(work, server, from, name, method);
            }
        }
    });
}

#[gpui::test]
fn leaving_power_save_requests_hints_usages_the_bulb_and_auto_completion_again(
    cx: &mut TestAppContext,
) {
    fixture(cx, |work, server| {
        let id = open(work, "resume.ts");
        go_to(work, 7);
        wait_passive(work, server, 0, "resume.ts");
        power_save(work, true);
        go_to(work, SOURCE.len());
        type_text(work, "x");
        synchronized(work);
        assert!(work.text(id).ends_with('x'));
        tick(work);
        drain(work, server);
        assert_absent(server, 0, "resume.ts", &[COMPLETION]);
        go_to(work, 7);
        let from = server.messages().len();
        power_save(work, false);
        wait_passive(work, server, from, "resume.ts");
        go_to(work, SOURCE.len() + 1);
        type_text(work, "y");
        synchronized(work);
        assert!(work.text(id).ends_with("xy"));
        tick(work);
        wait_for(work, server, from, "resume.ts", COMPLETION);
        draw_until(work, "automatic completion did not resume", |work| {
            work.read(|view, _| {
                view.documents
                    .active()
                    .unwrap()
                    .completion
                    .showing
                    .as_ref()
                    .is_some_and(|list| !list.manual)
            })
        });
        assert_absent(server, from, "resume.ts", &[OPEN]);
    });
}

#[gpui::test]
fn the_gate_reads_only_cached_fields_on_the_keystroke_path(cx: &mut TestAppContext) {
    use crate::state::analysis::{Passive, policy_level_lookups};

    fixture(cx, |work, _| {
        let id = open(work, "cached.ts");
        work.update(|view, _, cx| {
            // The status widget reads the own level for its label. Test the
            // passive producers independently of that status presentation.
            view.hide_highlighting_widget_for_driver();
            cx.notify();
        });
        for on in [false, true] {
            power_save(work, on);
            let before = policy_level_lookups();
            let version = work.read(|view, _| view.documents.get(id).unwrap().version);
            work.keys("9 backspace");
            draw(work);
            work.read(|view, _| {
                let doc = view.documents.get(id).unwrap();
                assert_eq!(doc.version, version + 2);
                assert_eq!(view.analysis_allows(Passive::InlayHints, doc), !on);
            });
            assert_eq!(policy_level_lookups() - before, 0, "Power Save {on}");
        }
    });
}
