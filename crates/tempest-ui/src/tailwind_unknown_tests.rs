use crate::{
    refactor_test_support::Workbench,
    state::{
        css_definitions::Index,
        diagnostics::Severity,
        documents::DocumentId,
        lsp::tests::runtime,
        settings_dialog::Page,
        tailwind::SERVER as EXECUTABLE,
        tailwind_unknown::{CODE, Lint, SERVER},
    },
    web_completion_tests::{frame, messages, until_frame, with_web_servers},
};
use gpui::TestAppContext;
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};
use tempest_lsp::{sync::key_to_uri, web::ServerKind};
use tempest_project::{ChangeKind, ProjectChange};
use tempest_text::{EditCommand, EditKind};

const VOCABULARY: &str = "tailwind-unknown-vocabulary.json";
const KNOWN: &[&str] = &["flex", "w-[3px]", "md:hover:bg-red-500", "bg-red-500/50"];
const HOVER: &str = "textDocument/hover";

fn install(root: &Path) {
    fs::create_dir_all(root.join(EXECUTABLE).parent().unwrap()).unwrap();
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/web_lsp/fake-web-server.py"),
        root.join(EXECUTABLE),
    )
    .unwrap();
    fs::write(
        root.join("tailwind.config.js"),
        "module.exports = { darkMode: ['selector', '.night'] };",
    )
    .unwrap();
    fs::write(root.join("entry.css"), "@import 'tailwindcss';").unwrap();
    fs::write(root.join("custom.scss"), ".project-card { color: red; }").unwrap();
    fs::write(root.join(VOCABULARY), json!(KNOWN).to_string()).unwrap();
}

fn drive(work: &mut Workbench, id: DocumentId) {
    let deadline = Instant::now() + Duration::from_secs(8);
    while !work.read(|view, _| view.tailwind_unknown_settled(id)) {
        frame(work);
        work.visual
            .executor()
            .advance_clock(Duration::from_millis(50));
        assert!(
            Instant::now() < deadline,
            "Tailwind check for document {id} did not settle"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn hints(work: &Workbench, id: DocumentId) -> Vec<(String, String)> {
    work.read(|view, _| {
        let doc = view.documents.get(id).unwrap();
        let buffer = doc.buffer.as_ref().unwrap();
        doc.diagnostics
            .entries
            .iter()
            .filter(|entry| entry.server == SERVER)
            .map(|entry| {
                assert_eq!(entry.severity, Severity::Hint);
                assert_eq!(entry.source.as_deref(), Some("tailwindcss"));
                assert_eq!(entry.code.as_deref(), Some(CODE));
                (
                    buffer.slice(entry.range.clone()).unwrap().to_string(),
                    entry.message.clone(),
                )
            })
            .collect()
    })
}

fn hover_tokens(work: &Workbench, name: &str, source: &str) -> Vec<String> {
    messages(&work.root, HOVER)
        .into_iter()
        .filter(|message| {
            message["params"]["textDocument"]["uri"]
                .as_str()
                .unwrap()
                .ends_with(name)
        })
        .map(|message| {
            let position = &message["params"]["position"];
            let line = source
                .lines()
                .nth(position["line"].as_u64().unwrap() as usize)
                .unwrap();
            let mut units = position["character"].as_u64().unwrap() as usize;
            let byte = line
                .char_indices()
                .find_map(|(byte, ch)| {
                    if units == 0 {
                        Some(byte)
                    } else {
                        units -= ch.len_utf16();
                        None
                    }
                })
                .unwrap();
            line[byte..]
                .split(|ch: char| ch.is_whitespace() || matches!(ch, '"' | '\''))
                .next()
                .unwrap()
                .to_owned()
        })
        .collect()
}

#[gpui::test]
fn static_hints_follow_the_debounce_cache_watchers_restart_and_gates(cx: &mut TestAppContext) {
    with_web_servers(cx, install, |work, fixture| {
        let config_dir = fixture.temp.path().join("settings");
        fs::create_dir(&config_dir).unwrap();
        let index = Index::build(&work.root, Default::default(), None, || false)
            .unwrap()
            .unwrap();
        work.update(|view, _, _| {
            view.config_directory = Some(config_dir.clone());
            view.css_definitions = Some(index.into());
        });
        let text = r#"const title = "🪻"; export const Card = <><div className="flex w-[3px] md:hover:bg-red-500 bg-red-500/50 md:bg-gren-500 project-card hover:project-card night group peer flex" /><div className={clsx("skip-this")} /></>;"#;
        let id = work.open(&work.write("card.tsx", text));
        until_frame(work, "Tailwind acknowledged the document", |work| {
            work.read(|view, _| {
                view.synced_tailwind_document(view.documents.get(id).unwrap())
                    .is_some()
            })
        });
        assert!(messages(&work.root, HOVER).is_empty());
        drive(work, id);
        assert_eq!(
            hints(work, id),
            [(
                "md:bg-gren-500".into(),
                "Unknown class `md:bg-gren-500`".into()
            )]
        );
        work.read(|view, _| {
            assert!(
                view.documents
                    .get(id)
                    .unwrap()
                    .diagnostics
                    .entries
                    .iter()
                    .any(|entry| {
                        entry.server != SERVER && entry.code.as_deref() == Some("cssConflict")
                    })
            );
        });
        let mut tokens = hover_tokens(work, "card.tsx", text);
        tokens.sort_unstable();
        assert_eq!(
            tokens,
            [
                "bg-red-500/50",
                "flex",
                "hover:project-card",
                "md:bg-gren-500",
                "md:hover:bg-red-500",
                "project-card",
                "w-[3px]"
            ]
        );

        work.update(|view, _, cx| {
            view.select_at(text.len(), false, false, cx);
            view.edit(EditCommand::Insert(" "), EditKind::Isolated, cx);
        });
        assert_eq!(messages(&work.root, HOVER).len(), tokens.len());
        drive(work, id);
        assert_eq!(messages(&work.root, HOVER).len(), tokens.len());

        let mut now_known = KNOWN.to_vec();
        now_known.push("md:bg-gren-500");
        fs::write(work.root.join(VOCABULARY), json!(now_known).to_string()).unwrap();
        work.update(|view, _, cx| {
            view.tailwind_inputs_changed(
                &[ProjectChange {
                    path: "entry.css".into(),
                    kind: ChangeKind::Changed,
                }],
                cx,
            )
        });
        drive(work, id);
        assert!(hints(work, id).is_empty());
        assert_eq!(messages(&work.root, HOVER).len(), tokens.len() * 2);
        assert!(!messages(&work.root, "workspace/didChangeWatchedFiles").is_empty());

        fs::write(work.root.join(VOCABULARY), json!(KNOWN).to_string()).unwrap();
        let original = work.read(|view, _| view.tailwind_document_server(id).unwrap().1.process_id);
        work.update(|view, _, cx| view.restart_web_language_servers(cx));
        drive(work, id);
        assert_eq!(hints(work, id).len(), 1);
        assert_eq!(messages(&work.root, HOVER).len(), tokens.len() * 3);
        assert!(!crate::state::lsp::tests::process_group_alive(
            original as i32
        ));

        work.update(|view, _, cx| view.set_power_save(true, cx));
        assert!(hints(work, id).is_empty());
        work.visual.executor().advance_clock(Duration::from_secs(2));
        frame(work);
        assert_eq!(messages(&work.root, HOVER).len(), tokens.len() * 3);
        work.update(|view, _, cx| view.set_power_save(false, cx));
        drive(work, id);
        assert_eq!(hints(work, id).len(), 1);
        let resumed = messages(&work.root, HOVER).len();

        work.update(|view, window, cx| view.open_settings_dialog(Page::WebLanguages, window, cx));
        frame(work);
        work.update(|view, _, cx| {
            view.web_lsp.settings_scroll.scroll_to_bottom();
            cx.notify();
        });
        frame(work);
        work.click("settings-tailwind-unknown-class");
        assert!(hints(work, id).is_empty());
        assert!(work.read(|view, _| view.settings.tailwind_unknown_class == Lint::Off));
        assert!(
            fs::read_to_string(config_dir.join("settings.json"))
                .unwrap()
                .contains(r#""tailwind.lint.unknownClass": "off""#)
        );
        work.visual.executor().advance_clock(Duration::from_secs(2));
        frame(work);
        assert_eq!(messages(&work.root, HOVER).len(), resumed);
    });
}

#[gpui::test]
fn old_and_unmapped_projects_never_publish_a_hint_flood(cx: &mut TestAppContext) {
    with_web_servers(cx, install, |work, _| {
        let text = r#"<div className="flex bg-gren-500 grow" />"#;
        for name in ["legacy.tsx", "unmapped.tsx"] {
            let id = work.open(&work.write(name, text));
            drive(work, id);
            assert!(hints(work, id).is_empty());
        }
        assert!(hover_tokens(work, "unmapped.tsx", text).is_empty());
        assert!(hover_tokens(work, "legacy.tsx", text).is_empty());
    });
}

#[gpui::test]
fn tailwind_checks_tokens_past_the_first_batch(cx: &mut TestAppContext) {
    with_web_servers(cx, install, |work, _| {
        let classes = (0..520)
            .map(|index| format!("made-up-{index}"))
            .collect::<Vec<_>>()
            .join(" ");
        let text = format!(r#"<div className="flex {classes} bg-typo-bottom" />"#);
        let id = work.open(&work.write("large.tsx", &text));
        drive(work, id);
        let observed = hints(work, id);
        assert!(
            observed.iter().any(|(token, _)| token == "bg-typo-bottom"),
            "bottom typo was missing after {} hover requests",
            messages(&work.root, HOVER).len()
        );
        assert_eq!(observed.len(), 521);
        assert_eq!(messages(&work.root, HOVER).len(), 522);
    });
}

#[gpui::test]
fn tailwind_retries_unchecked_tokens_after_a_hover_batch_times_out(cx: &mut TestAppContext) {
    with_web_servers(
        cx,
        |root| {
            install(root);
            fs::write(root.join("stall-first-tailwind-hovers"), "").unwrap();
        },
        |work, _| {
            let classes = (0..500)
                .map(|index| format!("made-up-{index}"))
                .collect::<Vec<_>>()
                .join(" ");
            let text = format!(r#"<div className="{classes} bg-typo-bottom" />"#);
            let id = work.open(&work.write("timeout.tsx", &text));
            until_frame(
                work,
                "the first four hover requests reached the server",
                |work| {
                    work.visual
                        .executor()
                        .advance_clock(Duration::from_millis(20));
                    messages(&work.root, HOVER).len() == 4
                },
            );
            work.visual.executor().advance_clock(Duration::from_secs(9));
            drive(work, id);
            assert!(
                hover_tokens(work, "timeout.tsx", &text)
                    .iter()
                    .any(|token| token == "bg-typo-bottom"),
                "bottom typo was never requested after {} hover requests",
                messages(&work.root, HOVER).len()
            );
            assert!(
                hints(work, id)
                    .iter()
                    .any(|(token, _)| token == "bg-typo-bottom")
            );
        },
    );
}

#[gpui::test]
fn unknown_classes_never_request_a_project_in_an_untrusted_folder(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let project = tempfile::tempdir().unwrap();
    install(project.path());
    let mut work = Workbench::new(project.path(), cx);
    work.update(|view, _, cx| view.begin_folder_trust(project.path().join("trust"), cx));
    work.until("trust prompt", |work| {
        work.read(|view, _| view.trust_dialog_visible())
    });
    work.update(|view, _, cx| view.answer_folder_trust(false, cx));
    work.until("untrusted project", |work| {
        work.read(|view, _| view.server_trust() == Some(false))
    });
    let id = work.open(&work.write("card.tsx", r#"<div className="flex bg-gren-500" />"#));
    work.visual.executor().advance_clock(Duration::from_secs(2));
    frame(&mut work);
    assert!(work.read(|view, _| view.web_server_state(ServerKind::Tailwind).is_none()));
    assert!(hints(&work, id).is_empty());
    assert!(messages(&work.root, "@/tailwindCSS/getProject").is_empty());
}

#[gpui::test]
fn pinned_tailwind_v3_and_v4_publish_the_hint_only_on_the_misspelling(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    for (major, version) in [(3, "3.4.19"), (4, "4.3.5")] {
        let root =
            Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../fixtures/tailwind-v{major}"));
        assert!(
            tempest_lsp::web::local_tailwind_server(&root).is_some(),
            "Run fixtures/web-sample/prepare.sh first"
        );
        let trust = tempfile::tempdir().unwrap();
        let mut work = Workbench::new(&root, cx);
        work.update(|view, window, cx| {
            window.activate_window();
            view.settings.eslint_enabled = false;
            view.settings.project_errors = false;
            view.begin_folder_trust(trust.path().to_owned(), cx);
        });
        work.until("trust prompt", |work| {
            work.read(|view, _| view.trust_dialog_visible())
        });
        work.update(|view, _, cx| view.answer_folder_trust(true, cx));
        work.until("trust answer", |work| {
            work.read(|view, _| view.server_trust() == Some(true))
        });
        let id = work.open(&work.root.join("src/card.tsx"));
        let text = format!(
            r#"export const Card = <div className="flex prose w-[3px] md:hover:bg-red-500 bg-red-500/50 group peer {} bg-gren-500" />;"#,
            if major == 3 { "dark" } else { "p-13" }
        );
        work.update(|view, _, cx| {
            let end = view
                .documents
                .get(id)
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .len_bytes();
            view.select_at(0, false, false, cx);
            view.select_at(end, true, false, cx);
            view.edit(EditCommand::Insert(&text), EditKind::Isolated, cx);
        });
        until_frame(
            &mut work,
            "pinned server acknowledged the TSX edit",
            |work| {
                work.read(|view, _| {
                    view.synced_tailwind_document(view.documents.get(id).unwrap())
                        .is_some()
                })
            },
        );
        let (connection, uri, buffer) = work.read(|view, _| {
            let doc = view.documents.get(id).unwrap();
            let (connection, key, _) = view.synced_tailwind_document(doc).unwrap();
            (
                connection.clone(),
                key_to_uri(key).unwrap(),
                doc.buffer.as_ref().unwrap().snapshot(),
            )
        });
        runtime().block_on(async {
            tokio::time::timeout(Duration::from_secs(8), async {
                loop {
                    let project = connection
                        .router
                        .request("@/tailwindCSS/getProject", json!({"uri": uri}))
                        .await
                        .unwrap();
                    if project != Value::Null {
                        assert_eq!(project["version"], version);
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                for token in [
                    "flex",
                    "prose",
                    "w-[3px]",
                    "md:hover:bg-red-500",
                    "bg-red-500/50",
                    if major == 3 { "dark" } else { "p-13" },
                    "group",
                    "peer",
                    "bg-gren-500",
                ] {
                    let position = connection
                        .encoding
                        .position(&buffer, text.find(token).unwrap() + 1);
                    let reply = connection
                        .router
                        .request(
                            HOVER,
                            json!({"textDocument":{"uri":uri}, "position":position}),
                        )
                        .await
                        .unwrap();
                    assert_eq!(
                        reply.is_null(),
                        matches!(token, "dark" | "group" | "peer" | "bg-gren-500"),
                        "Tailwind {version} {token}: {reply}"
                    );
                    println!(
                        "Tailwind {version} TSX {token}: {}",
                        if reply.is_null() { "null" } else { "CSS" }
                    );
                }
            })
            .await
            .unwrap();
        });
        drive(&mut work, id);
        let observed = hints(&work, id);
        let web = work.update(|view, _, _| view.take_web_language_servers_for_shutdown());
        let typescript = work.update(|view, _, _| view.take_language_server_for_shutdown());
        for session in web.into_iter().chain(typescript) {
            runtime().block_on(session.shutdown());
        }
        assert_eq!(
            observed,
            [("bg-gren-500".into(), "Unknown class `bg-gren-500`".into())]
        );
        println!("Tailwind {version} TSX Hint: Unknown class `bg-gren-500`");
    }
}

// `custom.scss` defines `.project-card`. No Go to Definition has run, so the
// stylesheet index has never been built when the first hint pass publishes.
#[gpui::test]
fn a_project_stylesheet_class_is_not_hinted_before_go_to_definition(cx: &mut TestAppContext) {
    with_web_servers(cx, install, |work, _| {
        let text = r#"export const Card = <div className="flex project-card bg-gren-500" />;"#;
        let id = work.open(&work.write("card.tsx", text));
        until_frame(work, "Tailwind acknowledged the document", |work| {
            work.read(|view, _| {
                view.synced_tailwind_document(view.documents.get(id).unwrap())
                    .is_some()
            })
        });
        drive(work, id);
        assert_eq!(
            hints(work, id),
            [("bg-gren-500".into(), "Unknown class `bg-gren-500`".into())]
        );
    });
}

#[gpui::test]
fn a_mapped_html_document_with_only_unknown_classes_gets_hints(cx: &mut TestAppContext) {
    with_web_servers(cx, install, |work, _| {
        let id = work.open(&work.write("index.html", r#"<div class="bg-redd-500"></div>"#));
        drive(work, id);
        assert_eq!(
            hints(work, id),
            [("bg-redd-500".into(), "Unknown class `bg-redd-500`".into())]
        );
    });
}
