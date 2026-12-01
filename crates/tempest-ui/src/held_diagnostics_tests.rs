use crate::{
    actions,
    refactor_test_support::{Workbench, with_server},
    state::{
        analysis::Level,
        diagnostics::Severity,
        documents::DocumentId,
        lsp::tests::Fixture,
        problems_window::{Filter, Tab},
        project_problems::Status,
    },
    theme_adapter::{ThemeAdapter, color},
};
use gpui::TestAppContext;
use std::{fs, path::Path};
use tempest_text::{EditCommand, EditKind};

const SOURCE: &str = "// heading\nconst value = 1;\n";
const SCRIPT: &str = r#"
    if method in ('textDocument/didOpen', 'textDocument/didChange'):
        changed = method == 'textDocument/didChange'
        marker = '.skip-change' if changed else '.skip-open'
        if not os.path.exists(log + marker):
            doc = message['params']['textDocument']
            diagnostic = dict(
                range=dict(start=dict(line=1, character=6), end=dict(line=1, character=11)),
                severity=1, message='changed diagnostic' if changed else 'initial diagnostic')
            diagnostics = [] if os.path.exists(log + '.empty') else [diagnostic]
            send(dict(method='textDocument/publishDiagnostics', params=dict(
                uri=doc['uri'], version=doc['version'], diagnostics=diagnostics)))
    if method == 'textDocument/codeAction':
        send(dict(id=message['id'], result=[]))
"#;

fn fixture(cx: &mut TestAppContext, test: impl FnOnce(&mut Workbench, &Fixture)) {
    with_server(cx, SCRIPT, |work, server| {
        let script = fs::read_to_string(&server.server).unwrap().replace(
            "    if method in ('textDocument/didOpen', 'textDocument/didChange'):\n        doc",
            "    if False:\n        doc",
        );
        let script = script.replace(
            "capabilities=dict(executeCommandProvider=dict(commands=['_typescript.applyFixAllCodeAction']))",
            "capabilities=dict(codeActionProvider=True)",
        );
        fs::write(&server.server, script).unwrap();
        work.update(|view, _, cx| {
            view.settings.project_errors = false;
            cx.notify();
        });
        test(work, server);
    });
}

fn open_published(work: &mut Workbench, path: &Path) -> DocumentId {
    let id = work.open(path);
    work.until("the server did not publish for the open document", |work| {
        work.read(|view, _| {
            !view
                .documents
                .get(id)
                .unwrap()
                .diagnostics
                .entries
                .is_empty()
        })
    });
    id
}

fn set_level(work: &mut Workbench, level: Level) {
    work.update(|view, _, cx| view.set_highlighting_level(level, cx));
    work.settle();
}

fn power_save(work: &mut Workbench, on: bool) {
    work.update(|view, _, cx| view.set_power_save(on, cx));
    work.settle();
}

fn edit(work: &mut Workbench, text: &str) {
    work.update(|view, _, cx| view.edit(EditCommand::Insert(text), EditKind::Isolated, cx));
    work.settle();
}

fn stripe_marks(work: &mut Workbench) -> usize {
    work.visual.update(|window, cx| {
        let a = cx.global::<ThemeAdapter>();
        window
            .painted_quads()
            .iter()
            .filter(|quad| {
                quad.background == color(Severity::Error.color(&a.theme.color)).into()
                    && quad.bounds.size.width
                        == (a.scales.metric.scrollbar_mark_width * window.scale_factor()).into()
                    && quad.bounds.size.height
                        == (a.scales.metric.scrollbar_mark_height * window.scale_factor()).into()
            })
            .count()
    })
}

fn show_problems(work: &mut Workbench, tab: Tab) {
    if !work.read(|view, _| view.problems_window_showing()) {
        work.visual.dispatch_action(actions::Problems);
    }
    work.update(|view, _, cx| {
        view.problems_window.model.tab = tab;
        cx.notify();
    });
    work.settle();
}

fn assert_problems(work: &Workbench, errors: usize, rows: usize) {
    work.read(|view, _| {
        let model = &view.problems_window.model;
        assert_eq!(model.counts.get(Filter::Errors), errors);
        assert_eq!(model.tree().len(), rows);
    });
}

#[gpui::test]
fn syntax_only_hides_server_diagnostics_in_the_editor_stripe_and_problems(cx: &mut TestAppContext) {
    fixture(cx, |work, _| {
        let path = work.write("source.ts", SOURCE);
        let id = open_published(work, &path);
        show_problems(work, Tab::File);
        assert_problems(work, 1, 1);
        assert_eq!(stripe_marks(work), 1);
        assert!(work.read(|view, _| !view.diagnostic_targets.is_empty()));
        work.update(|view, _, cx| assert!(view.next_problem(cx)));
        work.settle();
        assert!(work.read(|view, _| view.diagnostic_hover_visible()));

        set_level(work, Level::Syntax);
        // Publish again after the policy and the server's generation have settled.
        edit(work, "new");
        work.until("didChange diagnostic did not arrive", |work| {
            work.read(|view, _| {
                let doc = view.documents.get(id).unwrap();
                doc.diagnostics
                    .entries
                    .iter()
                    .chain(doc.held.entries.iter())
                    .any(|entry| entry.message == "changed diagnostic")
            })
        });
        work.read(|view, _| {
            let doc = view.documents.get(id).unwrap();
            assert!(doc.diagnostics.entries.is_empty());
            assert_eq!(doc.held.entries.len(), 1);
            assert_eq!(doc.held.entries[0].message, "changed diagnostic");
            assert!(view.diagnostic_targets.is_empty());
            assert!(!view.diagnostic_hover_visible());
            assert_eq!(view.problem_counts().errors, 0);
        });
        assert_eq!(stripe_marks(work), 0);
        assert_problems(work, 0, 0);
        show_problems(work, Tab::Project);
        assert_problems(work, 0, 0);
    });
}

#[gpui::test]
fn next_error_skips_a_file_set_to_none(cx: &mut TestAppContext) {
    fixture(cx, |work, _| {
        let other = work.write("other.ts", SOURCE);
        open_published(work, &other);
        let path = work.write("source.ts", SOURCE);
        open_published(work, &path);
        set_level(work, Level::None);
        work.keys("f8 shift-f8");
        assert_eq!(caret(work), 0);
        work.open(&other);
        work.keys("f8");
        assert_eq!(caret(work), "// heading\nconst ".len());
    });
}

fn caret(work: &Workbench) -> usize {
    work.read(|view, _| view.documents.active().unwrap().selections.selections[0].head)
}

#[gpui::test]
fn back_to_all_problems_shows_the_held_diagnostics_without_a_new_publish(cx: &mut TestAppContext) {
    fixture(cx, |work, server| {
        let path = work.write("source.ts", SOURCE);
        let id = open_published(work, &path);
        set_level(work, Level::Syntax);
        assert!(work.read(|view, _| {
            view.documents
                .get(id)
                .unwrap()
                .diagnostics
                .entries
                .is_empty()
        }));
        let before = server.messages();
        assert!(
            before
                .iter()
                .any(|message| message["method"] == "textDocument/didOpen")
        );
        set_level(work, Level::All);
        assert_eq!(stripe_marks(work), 1);
        // The edit after both states drains any earlier messages through the peer.
        edit(work, "// after restoring diagnostics\n");
        work.until(
            "the server did not receive the edit after restoring",
            |_| {
                server
                    .messages()
                    .iter()
                    .any(|message| message["method"] == "textDocument/didChange")
            },
        );
        let after = server.messages();
        assert_eq!(&after[..before.len()], &before);
        assert_eq!(after[before.len()]["method"], "textDocument/didChange");
    });
}

#[gpui::test]
fn held_diagnostics_follow_edits_made_while_hidden(cx: &mut TestAppContext) {
    fixture(cx, |work, server| {
        let path = work.write("source.ts", SOURCE);
        let id = open_published(work, &path);
        let range = work.read(|view, _| {
            view.documents.get(id).unwrap().diagnostics.entries[0]
                .range
                .clone()
        });
        set_level(work, Level::Syntax);
        fs::write(server.log.with_extension("jsonl.skip-change"), "").unwrap();
        edit(work, "// inserted\n");
        work.until("the server did not receive the edit", |_| {
            server
                .messages()
                .iter()
                .any(|message| message["method"] == "textDocument/didChange")
        });
        set_level(work, Level::All);
        work.read(|view, _| {
            let doc = view.documents.get(id).unwrap();
            assert_eq!(doc.diagnostics.entries.len(), 1);
            assert_eq!(doc.diagnostics.entries[0].message, "initial diagnostic");
            let offset = "// inserted\n".len();
            assert_eq!(
                doc.diagnostics.entries[0].range,
                range.start + offset..range.end + offset
            );
        });
    });
}

#[gpui::test]
fn power_save_holds_every_file_and_turning_it_off_shows_them_again(cx: &mut TestAppContext) {
    fixture(cx, |work, _| {
        let first = work.write("first.ts", SOURCE);
        let second = work.write("second.ts", SOURCE);
        let ids = [open_published(work, &first), open_published(work, &second)];
        for on in [true, false] {
            power_save(work, on);
            work.read(|view, _| {
                for id in ids {
                    let doc = view.documents.get(id).unwrap();
                    assert_eq!(doc.diagnostics.entries.len(), usize::from(!on));
                    assert_eq!(doc.held.entries.len(), usize::from(on));
                }
            });
        }
    });
}

#[gpui::test]
fn a_restart_clears_held_diagnostics(cx: &mut TestAppContext) {
    fixture(cx, |work, server| {
        let path = work.write("source.ts", SOURCE);
        let id = open_published(work, &path);
        set_level(work, Level::Syntax);
        let old = work.read(|view, _| {
            assert_eq!(view.documents.get(id).unwrap().held.entries.len(), 1);
            view.lsp_epoch
        });
        fs::write(server.log.with_extension("jsonl.skip-open"), "").unwrap();
        work.update(|view, _, cx| assert!(view.restart_language_server(cx)));
        work.until(
            "the replacement language server did not open the document",
            |work| {
                work.read(|view, _| view.lsp_epoch != old && view.language_server_ready())
                    && server
                        .messages()
                        .iter()
                        .filter(|message| message["method"] == "textDocument/didOpen")
                        .count()
                        == 2
            },
        );
        set_level(work, Level::All);
        work.read(|view, _| {
            let doc = view.documents.get(id).unwrap();
            assert!(doc.diagnostics.entries.is_empty());
            assert!(doc.held.entries.is_empty());
            assert!(!doc.analysis.published);
        });
    });
}

fn run_compiler(work: &mut Workbench, server: &Fixture, output: &str) {
    work.write("tsconfig.json", "{}");
    fs::create_dir_all(work.root.join("node_modules/typescript/bin")).unwrap();
    work.write("node_modules/typescript/bin/tsc", "");
    fs::write(
        server.server.with_file_name("node"),
        format!("#!/bin/sh\nprintf '%s\\n' '{output}'\nexit 2\n"),
    )
    .unwrap();
    work.update(|view, _, cx| {
        view.settings.project_errors = true;
        cx.notify();
    });
    work.until("the compiler report did not arrive", |work| {
        work.read(|view, _| view.code_quality.project.problems.status == Status::Done)
    });
}

#[gpui::test]
fn compiler_rows_of_a_gated_path_are_hidden_even_without_an_open_tab(cx: &mut TestAppContext) {
    fixture(cx, |work, server| {
        let path = work.write("source.ts", SOURCE);
        let id = open_published(work, &path);
        set_level(work, Level::None);
        work.update(|view, _, cx| view.close_document(id, cx));
        run_compiler(
            work,
            server,
            "source.ts(2,7): error TS2322: Incompatible type",
        );
        show_problems(work, Tab::Project);
        assert!(work.read(|view, _| view.documents.get(id).is_none()));
        assert_problems(work, 0, 0);

        fs::write(server.log.with_extension("jsonl.skip-open"), "").unwrap();
        let id = work.open(&path);
        set_level(work, Level::All);
        work.update(|view, _, cx| view.close_document(id, cx));
        work.settle();
        assert_problems(work, 1, 2);
    });
}

#[gpui::test]
fn a_held_publish_still_suppresses_compiler_rows_for_that_file(cx: &mut TestAppContext) {
    fixture(cx, |work, server| {
        fs::write(server.log.with_extension("jsonl.skip-open"), "").unwrap();
        let path = work.write("source.ts", SOURCE);
        let id = work.open(&path);
        run_compiler(
            work,
            server,
            "source.ts(2,7): error TS2322: Incompatible type",
        );
        power_save(work, true);
        show_problems(work, Tab::Project);
        assert_problems(work, 1, 2);

        fs::write(server.log.with_extension("jsonl.empty"), "").unwrap();
        edit(work, "// no diagnostic on this publish\n");
        work.until("the empty TypeScript publish was not recorded", |work| {
            work.read(|view, _| view.documents.get(id).unwrap().analysis.published)
        });
        assert_problems(work, 0, 0);
        work.read(|view, _| {
            assert!(
                view.code_quality
                    .project
                    .problems
                    .rows
                    .contains_key(&Some(path))
            );
        });
    });
}

#[gpui::test]
fn context_actions_in_power_save_send_the_line_diagnostics(cx: &mut TestAppContext) {
    fixture(cx, |work, server| {
        let path = work.write("source.ts", SOURCE);
        let id = open_published(work, &path);
        work.keys("f8");
        assert_eq!(caret(work), "// heading\nconst ".len());
        power_save(work, true);
        assert!(work.read(|view, _| {
            view.documents
                .get(id)
                .unwrap()
                .diagnostics
                .entries
                .is_empty()
        }));
        work.keys("alt-enter");
        let mut request = None;
        work.until("the explicit code action was not sent", |_| {
            request = server
                .messages()
                .into_iter()
                .find(|message| message["method"] == "textDocument/codeAction");
            request.is_some()
        });
        let request = request.unwrap();
        let diagnostics = request["params"]["context"]["diagnostics"]
            .as_array()
            .unwrap();
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0]["message"], "initial diagnostic");
    });
}
