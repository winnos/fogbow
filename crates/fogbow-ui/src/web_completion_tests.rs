use crate::{
    refactor_test_support::Workbench,
    state::{
        actions::ActionId,
        completion::ResolveState,
        documents::DocumentId,
        lsp::tests::{Fixture, runtime},
    },
};
use gpui::TestAppContext;
use serde_json::Value;
use std::{
    fs,
    os::unix::fs::symlink,
    path::Path,
    time::{Duration, Instant},
};

pub(crate) fn with_web_servers(
    cx: &mut TestAppContext,
    configure: impl FnOnce(&Path),
    test: impl FnOnce(&mut Workbench, &Fixture),
) {
    with_web_servers_at(cx, false, configure, test)
}

/// The project folder of `through_symlink` opens as `LINKED_ROOT` inside the fixture.
pub(crate) const LINKED_ROOT: &str = "linked-project";

pub(crate) fn with_web_servers_at(
    cx: &mut TestAppContext,
    through_symlink: bool,
    configure: impl FnOnce(&Path),
    test: impl FnOnce(&mut Workbench, &Fixture),
) {
    cx.executor().allow_parking();
    let fixture = Fixture::new(false);
    let root = fixture.root.canonicalize().unwrap();
    let fake = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/web_lsp/fake-web-server.py");
    for name in ["vscode-css-language-server", "vscode-html-language-server"] {
        symlink(&fake, root.join("node_modules/.bin").join(name)).unwrap();
    }
    configure(&root);
    let opened = if through_symlink {
        let link = fixture.temp.path().join(LINKED_ROOT);
        symlink(&root, &link).unwrap();
        link
    } else {
        root.clone()
    };
    let mut work = Workbench::new(&opened, cx);
    work.update(|view, window, cx| {
        window.activate_window();
        view.settings.eslint_enabled = false;
        view.settings.project_errors = false;
        view.lsp_environment = fixture.environment.clone();
        view.begin_folder_trust(fixture.temp.path().join("support"), cx);
    });
    work.until("trust prompt", |work| {
        work.read(|v, _| v.trust_dialog_visible())
    });
    work.update(|view, _, cx| view.answer_folder_trust(true, cx));
    work.until("trust answer", |work| {
        work.read(|v, _| v.server_trust() == Some(true))
    });
    let result =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| test(&mut work, &fixture)));
    let web = work.update(|view, _, _| view.take_web_language_servers_for_shutdown());
    let ts = work.update(|view, _, _| view.take_language_server_for_shutdown());
    for session in web.into_iter().chain(ts) {
        runtime().block_on(session.shutdown());
    }
    if let Err(failure) = result {
        std::panic::resume_unwind(failure);
    }
}

pub(crate) fn open(work: &mut Workbench, name: &str, text: &str) -> DocumentId {
    let path = work.write(name, text);
    let id = work.open(&path);
    work.until("web server did not sync and publish diagnostics", |work| {
        work.read(|view, _| view.web_lsp_settled())
    });
    id
}

pub(crate) fn messages(root: &Path, method: &str) -> Vec<Value> {
    fs::read_dir(root)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("web-lsp-")
        })
        .flat_map(|path| {
            crate::lsp_trace::complete_records(&fs::read(path).unwrap()).collect::<Vec<_>>()
        })
        .filter(|value| value["method"] == method)
        .collect()
}

pub(crate) fn frame(work: &mut Workbench) {
    work.visual
        .update(|window, cx| window.simulate_next_frame(cx));
    work.settle();
}

#[track_caller]
pub(crate) fn until_frame(work: &mut Workbench, message: &str, ready: impl Fn(&Workbench) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        frame(work);
        if ready(work) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{message}: {}",
            work.read(|view, _| view.arrange_completion_scene_evidence())
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn ready(work: &mut Workbench, label: &str, resolved: bool) {
    until_frame(work, label, |work| {
        work.read(|view, _| view.json_completion_ready(label, resolved))
    });
}

fn invoke(work: &mut Workbench) {
    work.update(|view, _, cx| {
        assert!(
            ActionId::TriggerCompletion
                .spec()
                .enabled(&view.action_context(), true)
        );
        assert!(view.trigger_completion(cx));
    });
}

#[gpui::test]
fn css_family_and_html_completion_resolve_to_the_originating_server(cx: &mut TestAppContext) {
    with_web_servers(
        cx,
        |_| {},
        |work, fixture| {
            for (file, text, caret, label, language) in [
                ("style.css", "a { col }\n", 7, "color", "css"),
                (
                    "theme.scss",
                    "$accent: red;\na { col }\n",
                    21,
                    "color",
                    "scss",
                ),
                (
                    "legacy.less",
                    "@accent: red;\na { col }\n",
                    21,
                    "color",
                    "less",
                ),
                ("index.html", "<im\n<div cl>\n", 3, "img", "html"),
            ] {
                open(work, file, text);
                work.update(|view, _, cx| view.select_at(caret, false, false, cx));
                invoke(work);
                ready(work, label, true);
                work.read(|view, _| {
                    let list = view
                        .documents
                        .active()
                        .unwrap()
                        .completion
                        .showing
                        .as_ref()
                        .unwrap();
                    let ResolveState::Resolved(answer) =
                        &list.resolve[&list.view[list.selected].item]
                    else {
                        panic!("expected a resolved {language} item");
                    };
                    assert_eq!(
                        answer.documentation.as_ref().unwrap().text,
                        format!("**{language} resolved**")
                    );
                });
            }
            work.update(|view, _, cx| view.select_at("<im\n<div cl".len(), false, false, cx));
            invoke(work);
            ready(work, "class", true);
            let resolves = messages(&work.root, "completionItem/resolve");
            assert_eq!(resolves.len(), 5);
            assert!(
                fixture.messages().is_empty(),
                "web requests started the TypeScript server"
            );
        },
    );
}

#[gpui::test]
fn css_trigger_power_save_and_marked_text_follow_the_existing_completion_gates(
    cx: &mut TestAppContext,
) {
    with_web_servers(
        cx,
        |_| {},
        |work, _| {
            open(work, "style.css", "a { color }\n");
            work.update(|view, _, cx| view.select_at(9, false, false, cx));
            let complete = "textDocument/completion";
            work.visual.simulate_input(":");
            ready(work, "red", true);
            assert_eq!(
                messages(&work.root, complete)[0]["params"]["context"]["triggerCharacter"],
                ":"
            );

            work.update(|view, _, cx| {
                view.close_completion();
                view.set_power_save(true, cx);
                view.select_at(4, false, false, cx);
            });
            work.visual.simulate_input("col");
            advance_completion_delay(work);
            assert_eq!(messages(&work.root, complete).len(), 1);
            invoke(work);
            ready(work, "color", true);

            work.update(|view, _, cx| {
                view.close_completion();
                view.set_power_save(false, cx);
                view.select_at(4, false, false, cx);
            });
            let before = messages(&work.root, complete).len();
            work.mark("tiếng");
            assert!(work.bounds("completion-list").is_none());
            assert_eq!(messages(&work.root, complete).len(), before);
            assert!(!work.update(|view, _, cx| view.trigger_completion(cx)));
            work.update(|view, _, cx| {
                view.commit_composition();
                view.select_at(4, false, false, cx);
            });
            invoke(work);
            ready(work, "color", true);
        },
    );
}

fn advance_completion_delay(work: &mut Workbench) {
    frame(work);
    let delay = work.read(|view, _| view.settings.completion_delay);
    work.visual
        .executor()
        .advance_clock(Duration::from_millis(delay.into()));
    frame(work);
}

#[gpui::test]
fn typing_a_css_property_prefix_starts_automatic_completion(cx: &mut TestAppContext) {
    with_web_servers(
        cx,
        |_| {},
        |work, _| {
            open(work, "style.css", "a { }\n");
            work.update(|view, _, cx| view.select_at(4, false, false, cx));
            work.visual.simulate_input("col");
            advance_completion_delay(work);
            ready(work, "color", true);
            let requests = messages(&work.root, "textDocument/completion");
            assert_eq!(requests.len(), 1);
            assert_eq!(requests[0]["params"]["position"]["character"], 7);
        },
    );
}

#[gpui::test]
fn the_perf_tailwind_list_survives_the_switch_to_seeded_features(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let mut work = Workbench::new(&root, cx);
    work.update(|_, window, _| window.activate_window());
    let path = work.write("large.css", ".item-0 { color: #369; }\n");
    work.open(&path);
    frame(&mut work);
    work.read(|view, _| assert!(!view.web_lsp.seeded_features));
    work.update(|view, window, cx| view.prepare_perf_tailwind_completion(window, cx));
    until_frame(
        &mut work,
        "the seeded Tailwind list was never shown",
        |work| {
            work.read(|view, _| {
                view.completion_state().is_some_and(|state| {
                    state.visible && state.item_count == crate::web_perf::TAILWIND_ROWS
                })
            })
        },
    );
}
