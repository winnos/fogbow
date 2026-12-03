use crate::{
    foundation::Foundation,
    framework_lsp::framework_lsp_tests::{Workbench, fake_server, wait},
    state::lsp::tests::process_group_alive,
    vue_bridge::vue_bridge_tests::{select, traffic},
};
use gpui::{TestAppContext, VisualTestContext};
use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};
use tempest_lsp::web::ServerKind;
use tempest_project::{ChangeKind, ProjectChange, ProjectEvent};

const ANGULAR: &str = "ngserver";
const HTML: &str = "vscode-html-language-server";
const TS: &str = "typescript-language-server";
const TAILWIND: &str = "tailwindcss-language-server";
const TEMPLATE: &str = "hero.component.html";
const COMPONENT: &str = "app.component.ts";

fn setup(cx: &mut TestAppContext, angular: bool, tailwind: bool) -> Workbench {
    let work = Workbench::new(cx, true, &[ANGULAR, HTML, TS]);
    cx.update(|app| app.bind_keys(crate::actions::key_bindings(app)));
    let root = &work.fixture.root;
    if angular {
        fs::write(
            root.join("package.json"),
            r#"{"dependencies":{"@angular/core":"22.3.2"}}"#,
        )
        .unwrap();
    }
    let sample =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/angular-sample/src/app");
    for name in [TEMPLATE, COMPONENT, "hero.component.ts"] {
        fs::copy(sample.join(name), root.join(name)).unwrap();
    }
    fs::write(
        root.join("server-target.ts"),
        "export const hero = 'Ada';\n",
    )
    .unwrap();
    if tailwind {
        fs::copy(
            fake_server(TAILWIND),
            root.join(crate::state::tailwind::SERVER),
        )
        .unwrap();
        fs::write(root.join("tailwind.config.js"), "module.exports = {};").unwrap();
    }
    work
}

fn opened(work: &Workbench, server: &str, file: &str) -> bool {
    traffic(work, server).iter().any(|frame| {
        frame["method"] == "textDocument/didOpen"
            && frame["params"]["textDocument"]["uri"]
                .as_str()
                .is_some_and(|uri| uri.ends_with(file))
    })
}

fn frame(work: &Workbench, cx: &mut TestAppContext) {
    VisualTestContext::from_window(work.window.into(), cx)
        .update(|window, cx| window.simulate_next_frame(cx));
}

fn complete_at(work: &Workbench, marker: &str, label: &str, cx: &mut TestAppContext) {
    select(work, marker, cx);
    // The platform activation callback can arrive after the first test frame.
    wait(cx, |cx| {
        VisualTestContext::from_window(work.window.into(), cx).update(|window, cx| {
            work.owner.read_with(cx, |view, _| {
                window.is_window_active() && view.focus_handle.is_focused(window)
            })
        })
    });
    let mut visual = VisualTestContext::from_window(work.window.into(), cx);
    visual.update(|window, cx| {
        work.owner.update(cx, |view, cx| {
            assert!(view.trigger_completion(cx));
            let doc = view.documents.active().unwrap();
            assert!(
                doc.completion.requesting.is_some(),
                "no request at {} in {}: TypeScript attached={}, window active={}, editor focused={}",
                doc.selections.selections[0].head,
                doc.name(),
                view.lsp_attached.contains_key(&doc.id),
                window.is_window_active(),
                view.focus_handle.is_focused(window),
            );
        });
    });
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        visual.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
        visual.run_until_parked();
        if work
            .owner
            .read_with(&visual, |view, _| view.json_completion_ready(label, false))
        {
            break;
        }
        if Instant::now() >= deadline {
            visual.update(|window, cx| {
                work.owner.read_with(cx, |view, _| {
                    panic!(
                        "expected {label}: {}; window active={}, editor focused={}, dialog={}",
                        view.arrange_completion_scene_evidence(),
                        window.is_window_active(),
                        view.focus_handle.is_focused(window),
                        view.dialog.is_some(),
                    );
                });
            });
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn external_completion(tailwind: bool, cx: &mut TestAppContext) -> Workbench {
    let work = setup(cx, true, tailwind);
    let id = work.open(TEMPLATE, cx);
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            view.angular_target(id).is_some()
                && view.web_document_server(id).is_some()
                && (!tailwind || view.tailwind_document_server(id).is_some())
        })
    });
    complete_at(&work, "{{ ", "ngserver-1", cx);
    work
}

fn resolved(work: &Workbench, server: &str, label: &str) -> bool {
    traffic(work, server).iter().any(|frame| {
        frame["method"] == "completionItem/resolve" && frame["params"]["label"] == label
    })
}

fn select_secondary(work: &Workbench, label: &str, cx: &mut TestAppContext) {
    let mut visual = VisualTestContext::from_window(work.window.into(), cx);
    visual.simulate_keystrokes("down down down");
    visual.run_until_parked();
    work.owner.read_with(&visual, |view, _| {
        let list = view
            .documents
            .active()
            .unwrap()
            .completion
            .showing
            .as_ref()
            .unwrap();
        assert_eq!(
            list.payload[list.view[list.selected].item as usize].label,
            label
        );
    });
}

#[gpui::test]
fn an_angular_html_file_attaches_to_both_servers(cx: &mut TestAppContext) {
    let work = setup(cx, true, false);
    work.open(TEMPLATE, cx);
    wait(cx, |_| {
        opened(&work, ANGULAR, TEMPLATE) && opened(&work, HTML, TEMPLATE)
    });
    cx.quit();
}

#[gpui::test]
fn an_html_file_outside_an_angular_project_attaches_only_to_html(cx: &mut TestAppContext) {
    let work = setup(cx, false, false);
    let id = work.open(TEMPLATE, cx);
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            view.web_document_server(id).is_some() && view.web_lsp.angular_scan.is_none()
        })
    });
    work.owner.read_with(cx, |view, _| {
        assert!(view.web_server_state(ServerKind::Angular).is_none())
    });
    assert!(!opened(&work, ANGULAR, TEMPLATE));
    cx.quit();
}

#[gpui::test]
fn angular_rows_lead_and_resolve_at_ngserver(cx: &mut TestAppContext) {
    let work = external_completion(false, cx);
    wait(cx, |cx| {
        frame(&work, cx);
        resolved(&work, ANGULAR, "ngserver-1")
    });
    work.owner.read_with(cx, |view, _| {
        let list = view
            .documents
            .active()
            .unwrap()
            .completion
            .showing
            .as_ref()
            .unwrap();
        let labels: Vec<_> = list
            .view
            .iter()
            .map(|row| list.payload[row.item as usize].label.as_str())
            .collect();
        assert_eq!(
            labels,
            [
                "ngserver-1",
                "ngserver-2",
                "ngserver-3",
                "vscode-html-language-server-1",
                "vscode-html-language-server-2",
                "vscode-html-language-server-3"
            ]
        );
    });
    assert!(!resolved(&work, HTML, "ngserver-1"));
    cx.quit();
}

#[gpui::test]
fn html_rows_still_resolve_at_the_html_server(cx: &mut TestAppContext) {
    let work = external_completion(false, cx);
    select_secondary(&work, "vscode-html-language-server-1", cx);
    wait(cx, |cx| {
        frame(&work, cx);
        resolved(&work, HTML, "vscode-html-language-server-1")
    });
    assert!(!resolved(&work, ANGULAR, "vscode-html-language-server-1"));
    cx.quit();
}

#[gpui::test]
fn tailwind_rows_keep_their_slot_beside_angular(cx: &mut TestAppContext) {
    let work = external_completion(true, cx);
    work.owner.read_with(cx, |view, _| {
        let list = view
            .documents
            .active()
            .unwrap()
            .completion
            .showing
            .as_ref()
            .unwrap();
        assert_eq!(list.view.len(), 9);
        for (index, prefix) in [(0, ANGULAR), (3, TAILWIND), (6, HTML)] {
            assert!(
                list.payload[list.view[index].item as usize]
                    .label
                    .starts_with(prefix)
            );
        }
    });
    select_secondary(&work, "tailwindcss-language-server-1", cx);
    wait(cx, |cx| {
        frame(&work, cx);
        resolved(&work, TAILWIND, "tailwindcss-language-server-1")
    });
    cx.quit();
}

fn component(cx: &mut TestAppContext) -> Workbench {
    let work = setup(cx, true, false);
    let id = work.open(COMPONENT, cx);
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            view.angular_target(id).is_some()
                && view.active_syntax_ready()
                && view.lsp_status.connection.is_some()
        })
    });
    work
}

#[gpui::test]
fn completion_inside_an_inline_template_goes_to_angular(cx: &mut TestAppContext) {
    let work = component(cx);
    complete_at(&work, "{{ ", "ngserver-1", cx);
    assert!(
        !traffic(&work, TS)
            .iter()
            .any(|frame| frame["method"] == "textDocument/completion")
    );
    cx.quit();
}

#[gpui::test]
fn completion_outside_the_template_goes_to_typescript(cx: &mut TestAppContext) {
    let work = component(cx);
    complete_at(&work, "title = ", "typescript-language-server-1", cx);
    assert!(
        !traffic(&work, ANGULAR)
            .iter()
            .any(|frame| frame["method"] == "textDocument/completion")
    );
    cx.quit();
}

#[gpui::test]
fn hover_appends_the_angular_section(cx: &mut TestAppContext) {
    use crate::state::markdown::{Block, Inline};
    let work = setup(cx, true, false);
    let id = work.open(TEMPLATE, cx);
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            view.angular_target(id).is_some() && view.web_document_server(id).is_some()
        })
    });
    select(&work, "{{ he", cx);
    work.owner
        .update(cx, |view, cx| assert!(view.show_hover(cx)));
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            view.hover_documentation.documentation.is_some()
        })
    });
    work.owner.read_with(cx, |view, _| {
        let blocks = &view
            .hover_documentation
            .documentation
            .as_ref()
            .unwrap()
            .model
            .blocks;
        let paragraph =
            |text: &str| Block::Paragraph(vec![Inline::Strong(vec![Inline::Text(text.into())])]);
        assert_eq!(
            blocks,
            &[
                paragraph("vscode-html-language-server hover"),
                paragraph("ngserver hover")
            ]
        );
    });
    cx.quit();
}

fn definition(work: &Workbench, marker: &str, target: &str, cx: &mut TestAppContext) {
    select(work, marker, cx);
    work.owner
        .update(cx, |view, cx| assert!(view.go_to_definition(cx)));
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            view.documents
                .active()
                .is_some_and(|doc| doc.name() == target)
        })
    });
    assert!(
        traffic(work, ANGULAR)
            .iter()
            .any(|frame| frame["method"] == "textDocument/definition")
    );
}

#[gpui::test]
fn definition_from_template_opens_the_component(cx: &mut TestAppContext) {
    let work = component(cx);
    definition(&work, "{{ tit", "server-target.ts", cx);
    cx.quit();
}

#[gpui::test]
fn definition_on_template_url_opens_the_html_file(cx: &mut TestAppContext) {
    let work = setup(cx, true, false);
    let id = work.open("hero.component.ts", cx);
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            view.angular_target(id).is_some() && view.active_syntax_ready()
        })
    });
    definition(&work, "templateUrl: './hero", TEMPLATE, cx);
    cx.quit();
}

#[gpui::test]
fn angular_notifications_are_ignored(cx: &mut TestAppContext) {
    let work = component(cx);
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            view.documents
                .active()
                .unwrap()
                .diagnostics
                .entries
                .iter()
                .any(|diagnostic| diagnostic.message == "Angular template problem")
        })
    });
    assert!(
        !traffic(&work, TS)
            .iter()
            .any(|frame| frame["method"] == "workspace/executeCommand")
    );
    cx.quit();
}

#[gpui::test]
fn detection_follows_a_manifest_change(cx: &mut TestAppContext) {
    let work = setup(cx, false, false);
    let id = work.open(TEMPLATE, cx);
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            view.web_document_server(id).is_some() && view.web_lsp.angular_scan.is_none()
        })
    });
    fs::write(
        work.fixture.root.join("package.json"),
        r#"{"dependencies":{"@angular/core":"22.3.2"}}"#,
    )
    .unwrap();
    watch_manifest(&work, cx);
    wait(cx, |_| opened(&work, ANGULAR, TEMPLATE));
    fs::write(work.fixture.root.join("package.json"), "{}").unwrap();
    watch_manifest(&work, cx);
    wait(cx, |_| {
        traffic(&work, ANGULAR)
            .iter()
            .any(|frame| frame["method"] == "textDocument/didClose")
    });
    assert!(
        work.owner
            .read_with(cx, |view, _| view.angular_target(id).is_none())
    );
    cx.quit();
}

fn watch_manifest(work: &Workbench, cx: &mut TestAppContext) {
    let tree = work
        .owner
        .read_with(cx, |view, _| view.project.as_ref().unwrap().clone());
    tree.update(cx, |tree, cx| {
        tree.handle_watch_event(
            Ok(ProjectEvent::Changes(vec![ProjectChange {
                path: "package.json".into(),
                kind: ChangeKind::Changed,
            }])),
            cx,
        )
    });
}

#[gpui::test]
fn ngserver_is_launched_with_probe_locations(cx: &mut TestAppContext) {
    let work = component(cx);
    let metadata: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(work.fixture.root.join("server-ngserver.json")).unwrap(),
    )
    .unwrap();
    let modules = work
        .fixture
        .root
        .canonicalize()
        .unwrap()
        .join("node_modules");
    assert_eq!(
        &metadata["argv"].as_array().unwrap()[1..],
        [
            serde_json::json!("--stdio"),
            serde_json::json!("--tsProbeLocations"),
            serde_json::json!(modules),
            serde_json::json!("--ngProbeLocations"),
            serde_json::json!(modules),
        ]
    );
    cx.quit();
}

#[gpui::test]
fn an_external_template_gets_ngserver_diagnostics(cx: &mut TestAppContext) {
    let work = setup(cx, true, false);
    let path = work.fixture.root.join(TEMPLATE);
    let source = fs::read_to_string(&path)
        .unwrap()
        .replacen("<h2>", "<h2>FAKE_ERROR ", 1);
    fs::write(&path, source).unwrap();
    let id = work.open(TEMPLATE, cx);
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            view.angular_target(id).is_some()
                && view
                    .documents
                    .get(id)
                    .unwrap()
                    .diagnostics
                    .entries
                    .iter()
                    .any(|entry| {
                        entry.source.as_deref() == Some(ANGULAR) && entry.message == "FAKE_ERROR"
                    })
        })
    });
    cx.quit();
}

fn ngserver_pid(work: &Workbench) -> i32 {
    let metadata: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(work.fixture.root.join("server-ngserver.json")).unwrap(),
    )
    .unwrap();
    metadata["pid"].as_i64().unwrap() as i32
}

#[gpui::test]
fn project_switch_and_quit_join_the_angular_session(cx: &mut TestAppContext) {
    let work = component(cx);
    let pid = ngserver_pid(&work);
    assert!(process_group_alive(pid));
    let next = work
        .fixture
        .root
        .canonicalize()
        .unwrap()
        .with_file_name("next");
    fs::create_dir(&next).unwrap();
    let mut visual = VisualTestContext::from_window(work.window.into(), cx);
    visual.update(|window, cx| {
        work.owner.update(cx, |view, cx| {
            view.request_project_switch(next.clone(), window, cx)
        });
    });
    wait(cx, |cx| {
        let owner = work.window.root(cx).unwrap().read_with(cx, |root, _| {
            root.view().clone().downcast::<Foundation>().unwrap()
        });
        owner.read_with(cx, |view, _| {
            view.project_root.as_deref() == Some(next.as_path())
        })
    });
    assert!(!process_group_alive(pid));

    let work = component(cx);
    let pid = ngserver_pid(&work);
    assert!(process_group_alive(pid));
    work.owner.update(cx, |view, cx| view.request_quit(cx));
    cx.quit();
    assert!(!process_group_alive(pid));
}
