use crate::{
    actions,
    refactor_test_support::{Workbench, with_server},
    state::{
        analysis::{Level, SYNTAX_SERVER},
        documents::DocumentId,
        lsp::tests::{Fixture, runtime},
        problems_window::Filter,
    },
};
use gpui::TestAppContext;
use std::{fs, time::Duration};
use tempest_text::{EditCommand, EditKind};

const BROKEN: &str = "foo(";
const QUIET_MS: u64 = 300;
const SCRIPT: &str = r#"
    if method in ('textDocument/didOpen', 'textDocument/didChange') and os.path.exists(log + '.publish'):
        doc = message['params']['textDocument']
        send(dict(method='textDocument/publishDiagnostics', params=dict(
            uri=doc['uri'], version=doc['version'], diagnostics=[])))
"#;

fn fixture(cx: &mut TestAppContext, test: impl FnOnce(&mut Workbench, &Fixture)) {
    with_server(cx, SCRIPT, |work, server| {
        let script = fs::read_to_string(&server.server).unwrap().replace(
            "    if method in ('textDocument/didOpen', 'textDocument/didChange'):\n        doc",
            "    if False:\n        doc",
        );
        fs::write(&server.server, script).unwrap();
        work.update(|view, _, cx| {
            view.settings.project_errors = false;
            cx.notify();
        });
        test(work, server);
        work.until("the fake TypeScript server did not start", |work| {
            work.read(|view, _| view.language_server_ready())
        });
    });
}

fn open(work: &mut Workbench, name: &str, text: &str) -> DocumentId {
    let path = work.write(name, text);
    let id = work.open(&path);
    assert!(work.read(|view, _| view.active_syntax_ready()));
    id
}

fn set_level(work: &mut Workbench, level: Level) {
    work.update(|view, _, cx| view.set_highlighting_level(level, cx));
    work.settle();
}

fn append(work: &mut Workbench, id: DocumentId, text: &str) {
    let at = work.text(id).len();
    work.update(|view, _, cx| {
        view.select_at(at, false, false, cx);
        view.edit(EditCommand::Insert(text), EditKind::Isolated, cx);
    });
    work.settle();
    assert!(work.read(|view, _| view.active_syntax_ready()));
}

fn tick(work: &mut Workbench, milliseconds: u64) {
    work.visual
        .executor()
        .advance_clock(Duration::from_millis(milliseconds));
    work.settle();
}

fn counts(work: &Workbench, id: DocumentId) -> (usize, usize) {
    work.read(|view, _| {
        let doc = view.documents.get(id).unwrap();
        let count = |store: &crate::state::diagnostics::Diagnostics| {
            store
                .entries
                .iter()
                .filter(|d| d.server == SYNTAX_SERVER)
                .count()
        };
        (count(&doc.diagnostics), count(&doc.held))
    })
}

fn publish(work: &mut Workbench, server: &Fixture, id: DocumentId) {
    fs::write(server.log.with_extension("jsonl.publish"), "").unwrap();
    append(work, id, "\n// request diagnostics");
    work.until("TypeScript did not publish the empty batch", |work| {
        work.read(|view, _| view.documents.get(id).unwrap().analysis.published)
    });
}

#[gpui::test]
fn a_new_error_appears_after_the_quiet_period_and_a_fixed_one_disappears_at_once(
    cx: &mut TestAppContext,
) {
    fixture(cx, |work, _| {
        let id = open(work, "source.ts", "foo");
        set_level(work, Level::Syntax);
        append(work, id, "(");
        assert!(!work.read(|view, _| view.syntax_errors_settled()));
        tick(work, 100);
        append(work, id, " ");
        tick(work, QUIET_MS - 1);
        assert_eq!(counts(work, id), (0, 0));
        tick(work, 1);
        assert_eq!(counts(work, id), (1, 0));
        assert!(work.read(|view, _| view.syntax_errors_settled()));
        append(work, id, ")");
        assert_eq!(counts(work, id), (0, 0));
        assert!(work.read(|view, _| view.syntax_errors_settled()));
    });
}

#[gpui::test]
fn all_problems_yields_to_the_first_typescript_publish(cx: &mut TestAppContext) {
    fixture(cx, |work, server| {
        let id = open(work, "source.ts", BROKEN);
        tick(work, QUIET_MS);
        assert_eq!(counts(work, id), (1, 0));
        publish(work, server, id);
        assert_eq!(counts(work, id), (0, 1));
        work.update(|view, _, cx| view.set_power_save(true, cx));
        work.settle();
        assert_eq!(counts(work, id), (1, 0));
    });
}

#[gpui::test]
fn syntax_only_keeps_them_while_typescript_publishes(cx: &mut TestAppContext) {
    fixture(cx, |work, server| {
        let id = open(work, "source.ts", BROKEN);
        set_level(work, Level::Syntax);
        publish(work, server, id);
        tick(work, QUIET_MS);
        assert_eq!(counts(work, id), (1, 0));
    });
}

#[gpui::test]
fn none_hides_them(cx: &mut TestAppContext) {
    fixture(cx, |work, _| {
        let id = open(work, "source.ts", BROKEN);
        set_level(work, Level::None);
        tick(work, QUIET_MS);
        assert_eq!(counts(work, id), (0, 1));
        set_level(work, Level::Syntax);
        assert_eq!(counts(work, id), (1, 0));
    });
}

#[gpui::test]
fn an_untrusted_folder_still_shows_them(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let project = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(project.path(), cx);
    work.update(|view, _, cx| {
        view.lsp_environment.path = support.path().as_os_str().into();
        view.begin_folder_trust(support.path().to_owned(), cx);
    });
    work.settle();
    work.update(|view, _, cx| view.answer_folder_trust(false, cx));
    let id = open(&mut work, "source.ts", BROKEN);
    assert_eq!(work.read(|view, _| view.server_trust()), Some(false));
    work.until("server discovery did not settle", |work| {
        work.read(|view, _| {
            matches!(
                view.lsp_status.state,
                Some(tempest_lsp::lifecycle::State::NotFound(_))
            )
        })
    });
    tick(&mut work, QUIET_MS);
    assert_eq!(counts(&work, id), (1, 0));
    if let Some(session) = work.update(|view, _, _| view.take_language_server_for_shutdown()) {
        runtime().block_on(session.shutdown());
    }
}

#[gpui::test]
fn they_step_with_next_error_and_list_in_problems_as_syntax(cx: &mut TestAppContext) {
    fixture(cx, |work, _| {
        let source = "const valid = 0;\nfoo(";
        let id = open(work, "source.ts", source);
        tick(work, QUIET_MS);
        work.keys("f8");
        work.read(|view, _| {
            let doc = view.documents.get(id).unwrap();
            assert_eq!(
                doc.selections.selections[0].head,
                source.find("foo").unwrap()
            );
            assert_eq!(doc.diagnostics.entries[0].source.as_deref(), Some("syntax"));
        });
        work.visual.dispatch_action(actions::Problems);
        work.settle();
        assert_eq!(
            work.read(|view, _| view.problems_window.model.counts.get(Filter::Errors)),
            1
        );
        assert!(work.bounds("problems-detail-Syntax").is_some());
    });
}

#[gpui::test]
fn after_a_restart_syntax_errors_show_again_until_typescript_publishes(cx: &mut TestAppContext) {
    fixture(cx, |work, server| {
        fs::write(server.log.with_extension("jsonl.publish"), "").unwrap();
        let ids = [
            open(work, "first.ts", BROKEN),
            open(work, "second.ts", BROKEN),
        ];
        work.until("both documents must have a TypeScript publish", |work| {
            work.read(|view, _| {
                ids.iter()
                    .all(|&id| view.documents.get(id).unwrap().analysis.published)
            })
        });
        tick(work, QUIET_MS);
        for id in ids {
            assert_eq!(counts(work, id), (0, 1));
        }
        fs::remove_file(server.log.with_extension("jsonl.publish")).unwrap();
        work.update(|view, _, cx| assert!(view.restart_language_server(cx)));
        work.settle();
        for id in ids {
            assert_eq!(counts(work, id), (1, 0));
        }
        work.until("replacement server did not open both documents", |_| {
            server
                .messages()
                .iter()
                .filter(|message| message["method"] == "textDocument/didOpen")
                .count()
                == 4
        });
        publish(work, server, ids[1]);
        assert_eq!(counts(work, ids[0]), (1, 0));
        assert_eq!(counts(work, ids[1]), (0, 1));
    });
}
