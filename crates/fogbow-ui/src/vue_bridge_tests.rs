use crate::{
    framework_lsp::framework_lsp_tests::{Workbench, wait},
    state::{
        documents::DocumentId,
        lsp::{
            Command, Event, Session,
            tests::{process_group_alive, runtime},
        },
        vue_bridge::{EXECUTE, HOLD, REQUEST, RESPONSE},
    },
};
use gpui::{EntityInputHandler, TestAppContext, VisualTestContext};
use serde_json::{Value, json};
use std::{fs, time::Duration};

const VUE: &str = "vue-language-server";
const TYPESCRIPT: &str = "typescript-language-server";
const APP: &str = "App.vue";

pub(crate) fn workbench(cx: &mut TestAppContext, trusted: bool, typescript: bool) -> Workbench {
    let binaries = if typescript {
        &[VUE, TYPESCRIPT][..]
    } else {
        &[VUE][..]
    };
    let work = Workbench::new(cx, trusted, binaries);
    let plugin = work
        .fixture
        .root
        .join("node_modules/@vue/typescript-plugin");
    fs::create_dir_all(&plugin).unwrap();
    fs::write(
        plugin.join("package.json"),
        r#"{"name":"@vue/typescript-plugin","version":"3.3.14"}"#,
    )
    .unwrap();
    if !typescript {
        fs::remove_file(
            work.fixture
                .root
                .join("node_modules/.bin/typescript-language-server"),
        )
        .unwrap();
    }
    fs::write(
        work.fixture.root.join("server-target.ts"),
        "export const target = 1;\n",
    )
    .unwrap();
    work
}

pub(crate) fn traffic(work: &Workbench, server: &str) -> Vec<Value> {
    let log = work.fixture.root.join(format!("traffic-{server}.jsonl"));
    crate::lsp_trace::complete_records(&fs::read(log).unwrap_or_default()).collect()
}

pub(crate) fn ready(work: &Workbench, id: DocumentId, cx: &mut TestAppContext) {
    work.ready(cx);
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            view.active_syntax_ready() && view.vue_guest_target(id).is_some()
        })
    });
}

pub(crate) fn select(work: &Workbench, marker: &str, cx: &mut TestAppContext) {
    let mut visual = VisualTestContext::from_window(work.window.into(), cx);
    visual.update(|window, cx| {
        window.activate_window();
        work.owner.update(cx, |view, cx| {
            view.focus_editor(window, cx);
            let doc = view.documents.active().unwrap();
            let text = doc.buffer.as_ref().unwrap().to_string();
            view.select_at(text.find(marker).unwrap() + marker.len(), false, false, cx);
        });
    });
}

fn bridge_reply(work: &Workbench, id: u64) -> Option<Value> {
    traffic(work, VUE)
        .into_iter()
        .find(|frame| frame["method"] == RESPONSE && frame["params"][0][0] == id)
        .map(|frame| frame["params"][0][1].clone())
}

fn send_fake_request(work: &Workbench, id: u64, cx: &mut TestAppContext) {
    work.owner.update(cx, |view, cx| {
        let vue = view.vue_peer().unwrap();
        let path = view.documents.active().unwrap().key().unwrap().path();
        let request = json!([[id, "_vue:projectInfo", {"file":path,"hold":true}]]);
        view.receive_vue_request(vue, request, cx);
    });
}

#[gpui::test]
fn a_tsserver_request_is_forwarded_and_answered(cx: &mut TestAppContext) {
    let work = workbench(cx, true, true);
    work.open(APP, cx);
    wait(cx, |_| bridge_reply(&work, 1).is_some());
    let ts = traffic(&work, TYPESCRIPT);
    let opened = ts
        .iter()
        .position(|frame| frame["method"] == "textDocument/didOpen")
        .unwrap();
    let forwarded = ts
        .iter()
        .position(|frame| {
            frame["method"] == "workspace/executeCommand" && frame["params"]["command"] == EXECUTE
        })
        .unwrap();
    assert!(opened < forwarded);
    assert_eq!(ts[forwarded]["params"]["arguments"][0], "_vue:projectInfo");
    assert_eq!(
        bridge_reply(&work, 1).unwrap()["names"],
        json!(["HelloCard"])
    );
    cx.quit();
}

#[gpui::test]
fn the_response_keeps_the_request_id(cx: &mut TestAppContext) {
    let work = workbench(cx, true, true);
    let id = work.open(APP, cx);
    ready(&work, id, cx);
    send_fake_request(&work, 197, cx);
    wait(cx, |_| bridge_reply(&work, 197).is_some());
    assert_eq!(
        bridge_reply(&work, 197).unwrap()["command"],
        "_vue:projectInfo"
    );
    cx.quit();
}

#[gpui::test]
fn a_request_before_the_guest_opens_waits_for_it(cx: &mut TestAppContext) {
    let work = workbench(cx, true, true);
    let held = work.fixture.root.join("hold-typescript-initialize");
    fs::write(&held, "").unwrap();
    let id = work.open(APP, cx);
    work.ready(cx);
    wait(cx, |cx| {
        work.owner
            .read_with(cx, |view, _| !view.web_lsp.vue_bridge.pending.is_empty())
    });
    assert!(bridge_reply(&work, 1).is_none());
    assert!(
        !traffic(&work, TYPESCRIPT)
            .iter()
            .any(|frame| frame["method"] == "workspace/executeCommand")
    );
    fs::remove_file(&held).unwrap();
    ready(&work, id, cx);
    wait(cx, |_| bridge_reply(&work, 1).is_some());
    assert_ne!(bridge_reply(&work, 1), Some(Value::Null));
    cx.quit();
}

#[gpui::test]
fn a_request_times_out_to_null_after_the_hold(cx: &mut TestAppContext) {
    let work = workbench(cx, true, true);
    let held = work.fixture.root.join("hold-typescript-initialize");
    fs::write(&held, "").unwrap();
    work.open(APP, cx);
    work.ready(cx);
    wait(cx, |cx| {
        work.owner
            .read_with(cx, |view, _| !view.web_lsp.vue_bridge.pending.is_empty())
    });
    cx.executor().advance_clock(HOLD - Duration::from_millis(1));
    cx.run_until_parked();
    assert!(bridge_reply(&work, 1).is_none());
    cx.executor().advance_clock(Duration::from_millis(1));
    wait(cx, |_| bridge_reply(&work, 1).is_some());
    assert_eq!(bridge_reply(&work, 1), Some(Value::Null));
    fs::remove_file(&held).unwrap();
    cx.quit();
}

#[gpui::test]
fn a_missing_typescript_session_answers_null(cx: &mut TestAppContext) {
    let work = workbench(cx, true, false);
    work.open(APP, cx);
    work.ready(cx);
    wait(cx, |cx| {
        work.owner
            .read_with(cx, |view, _| !view.web_lsp.vue_bridge.pending.is_empty())
    });
    cx.executor().advance_clock(HOLD);
    wait(cx, |_| bridge_reply(&work, 1).is_some());
    assert_eq!(bridge_reply(&work, 1), Some(Value::Null));
    assert!(traffic(&work, TYPESCRIPT).is_empty());
    cx.quit();
}

#[gpui::test]
fn a_pending_request_gets_a_null_reply_after_a_typescript_restart(cx: &mut TestAppContext) {
    let work = workbench(cx, true, true);
    let id = work.open(APP, cx);
    ready(&work, id, cx);
    wait(cx, |_| bridge_reply(&work, 1).is_some());
    let held = work.fixture.root.join("hold-typescript-request");
    fs::write(&held, "").unwrap();
    send_fake_request(&work, 197, cx);
    wait(cx, |_| {
        traffic(&work, TYPESCRIPT)
            .iter()
            .any(|frame| frame["params"]["arguments"][1]["hold"] == true)
    });
    let old = work.owner.update(cx, |view, cx| {
        let old = view.typescript_peer().unwrap();
        assert!(view.restart_language_server(cx));
        old
    });
    fs::remove_file(&held).unwrap();
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            view.typescript_peer().is_some_and(|peer| peer != old) && !view.lsp_restart_running
        })
    });
    wait(cx, |_| bridge_reply(&work, 197).is_some());
    assert_eq!(bridge_reply(&work, 197), Some(Value::Null));
    send_fake_request(&work, 198, cx);
    wait(cx, |_| bridge_reply(&work, 198).is_some());
    assert_eq!(bridge_reply(&work, 197), Some(Value::Null));
    cx.quit();
}

#[gpui::test]
fn only_tsserver_request_is_forwarded(cx: &mut TestAppContext) {
    let work = workbench(cx, true, true);
    let root = work.fixture.root.clone();
    let environment = work.fixture.environment.clone();
    let source = fs::read_to_string(root.join(APP)).unwrap();
    runtime().block_on(async move {
        let (session, mut events) = Session::start_web(
            fogbow_lsp::web::ServerKind::Vue,
            root.clone(),
            true,
            environment,
        );
        session.send(Command::Open {
            key: fogbow_project::DocumentKey::new(root.join(APP)).unwrap(),
            language: "vue".into(),
            buffer: fogbow_text::Buffer::new(&source),
            version: 1,
        });
        let notifications = tokio::time::timeout(Duration::from_secs(8), async {
            let mut notifications = Vec::new();
            while let Some(event) = events.recv().await {
                match event {
                    Event::ServerNotification { method, .. } => notifications.push(method),
                    Event::Diagnostics { .. } => break,
                    _ => {}
                }
            }
            notifications
        })
        .await
        .unwrap();
        assert_eq!(notifications, [REQUEST]);
        session.shutdown().await;
    });
    cx.quit();
}

#[gpui::test]
fn the_typescript_session_starts_with_the_vue_plugin_when_trusted(cx: &mut TestAppContext) {
    let work = workbench(cx, true, true);
    let id = work.open(APP, cx);
    ready(&work, id, cx);
    let frames = traffic(&work, TYPESCRIPT);
    let init = frames
        .iter()
        .find(|frame| frame["method"] == "initialize")
        .unwrap();
    assert_eq!(
        init["params"]["initializationOptions"]["plugins"][0]["name"],
        "@vue/typescript-plugin"
    );
    assert_eq!(
        init["params"]["initializationOptions"]["plugins"][0]["languages"],
        json!(["vue"])
    );
    cx.quit();
}

#[gpui::test]
fn no_plugin_is_sent_when_untrusted_or_disabled(cx: &mut TestAppContext) {
    let untrusted = workbench(cx, false, true);
    wait(cx, |cx| {
        untrusted
            .owner
            .read_with(cx, |view, _| view.trust_dialog_visible())
    });
    untrusted
        .owner
        .update(cx, |view, cx| view.answer_folder_trust(false, cx));
    untrusted.open(APP, cx);
    assert!(traffic(&untrusted, TYPESCRIPT).is_empty());
    assert!(traffic(&untrusted, VUE).is_empty());

    let disabled = workbench(cx, true, true);
    wait(cx, |cx| {
        disabled
            .owner
            .read_with(cx, |view, _| view.server_trust() == Some(true))
    });
    disabled.owner.update(cx, |view, cx| {
        view.write_setting(
            |source| {
                crate::state::settings_write::edit_framework_server(
                    source,
                    "frameworks.vue.languageServer",
                    false,
                )
            },
            crate::typescript::SettingWrite::FrameworkLanguageServer,
            cx,
        )
        .unwrap();
        assert!(!view.settings.vue_language_server);
    });
    disabled.open("script.ts", cx);
    wait(cx, |cx| {
        disabled
            .owner
            .read_with(cx, |view, _| view.language_server_ready())
    });
    let frames = traffic(&disabled, TYPESCRIPT);
    let init = frames
        .iter()
        .find(|frame| frame["method"] == "initialize")
        .unwrap();
    assert!(
        init["params"]["initializationOptions"]
            .get("plugins")
            .is_none()
    );
    cx.quit();
}

#[gpui::test]
fn a_vue_file_alone_starts_the_typescript_session(cx: &mut TestAppContext) {
    let work = workbench(cx, true, true);
    let id = work.open(APP, cx);
    ready(&work, id, cx);
    work.owner.read_with(cx, |view, _| {
        assert_eq!(view.documents.tabs.len(), 1);
        assert!(view.language_server_ready());
        assert!(view.lsp_attached.is_empty());
    });
    cx.quit();
}

#[gpui::test]
fn typescript_status_for_vue_requires_a_trusted_folder(cx: &mut TestAppContext) {
    for trusted in [true, false] {
        let work = workbench(cx, trusted, true);
        let id = work.open(APP, cx);
        if trusted {
            ready(&work, id, cx);
        }
        let mut visual = VisualTestContext::from_window(work.window.into(), cx);
        visual.run_until_parked();
        assert_eq!(
            visual.debug_bounds("language-server-status").is_some(),
            trusted,
            "Vue status visibility with trusted={trusted}",
        );
    }
    cx.quit();
}

#[gpui::test]
fn typescript_status_for_vue_requires_the_vue_server_and_no_power_save(cx: &mut TestAppContext) {
    let work = workbench(cx, true, true);
    let id = work.open(APP, cx);
    ready(&work, id, cx);
    let mut visual = VisualTestContext::from_window(work.window.into(), cx);
    let mut visible = |visual: &mut VisualTestContext| {
        visual.run_until_parked();
        visual.debug_bounds("language-server-status").is_some()
    };
    assert!(
        visible(&mut visual),
        "trusted Vue tab with the Vue server on"
    );

    work.owner
        .update(&mut visual, |view, cx| view.set_power_save(true, cx));
    assert!(!visible(&mut visual), "Power Save is on");
    work.owner
        .update(&mut visual, |view, cx| view.set_power_save(false, cx));
    assert!(visible(&mut visual), "Power Save is off again");

    work.owner.update(&mut visual, |view, cx| {
        view.write_setting(
            |source| {
                crate::state::settings_write::edit_framework_server(
                    source,
                    "frameworks.vue.languageServer",
                    false,
                )
            },
            crate::typescript::SettingWrite::FrameworkLanguageServer,
            cx,
        )
        .unwrap();
        assert!(!view.settings.vue_language_server);
    });
    assert!(!visible(&mut visual), "the Vue server is off");
    cx.quit();
}

#[gpui::test]
fn a_vue_document_is_a_typescript_guest_with_language_id_vue(cx: &mut TestAppContext) {
    let work = workbench(cx, true, true);
    let id = work.open(APP, cx);
    ready(&work, id, cx);
    assert!(
        traffic(&work, TYPESCRIPT)
            .iter()
            .any(|frame| frame["method"] == "textDocument/didOpen"
                && frame["params"]["textDocument"]["languageId"] == "vue")
    );
    cx.quit();
}

#[gpui::test]
fn closing_the_tab_closes_the_guest(cx: &mut TestAppContext) {
    let work = workbench(cx, true, true);
    let id = work.open(APP, cx);
    ready(&work, id, cx);
    work.owner
        .update(cx, |view, cx| view.close_document(id, cx));
    wait(cx, |_| {
        traffic(&work, TYPESCRIPT)
            .iter()
            .any(|frame| frame["method"] == "textDocument/didClose")
    });
    work.owner.read_with(cx, |view, _| {
        assert!(view.web_lsp.vue_bridge.guests.is_empty())
    });
    cx.quit();
}

#[gpui::test]
fn completion_in_a_script_block_goes_to_typescript(cx: &mut TestAppContext) {
    let work = workbench(cx, true, true);
    let id = work.open(APP, cx);
    ready(&work, id, cx);
    select(&work, "<Hello", cx);
    let mut visual = VisualTestContext::from_window(work.window.into(), cx);
    visual.update(|window, cx| window.simulate_next_frame(cx));
    visual.run_until_parked();
    visual.update(|_, cx| {
        work.owner.update(cx, |view, cx| {
            let doc = view.documents.active().unwrap();
            let text = doc.buffer.as_ref().unwrap().to_string();
            let marker = "count = ";
            view.select_at(text.find(marker).unwrap() + marker.len(), false, false, cx);
            assert!(view.trigger_completion(cx));
        });
    });
    wait(cx, |cx| {
        let mut visual = VisualTestContext::from_window(work.window.into(), cx);
        visual.update(|window, cx| window.simulate_next_frame(cx));
        work.owner
            .read_with(cx, |view, _| view.json_completion_ready("ts-in-vue", false))
    });
    assert!(
        traffic(&work, TYPESCRIPT)
            .iter()
            .any(|frame| frame["method"] == "textDocument/completion")
    );
    assert!(
        !traffic(&work, VUE)
            .iter()
            .any(|frame| frame["method"] == "textDocument/completion")
    );
    cx.quit();
}

#[gpui::test]
fn completion_at_the_script_end_goes_to_typescript(cx: &mut TestAppContext) {
    completion_at_closing_script_tag("const value = local.", cx);
    cx.quit();
}

#[gpui::test]
fn completion_in_an_empty_script_goes_to_typescript(cx: &mut TestAppContext) {
    completion_at_closing_script_tag("", cx);
    cx.quit();
}

fn completion_at_closing_script_tag(script: &str, cx: &mut TestAppContext) {
    let work = workbench(cx, true, true);
    let prefix = format!("<script setup lang=\"ts\">{script}");
    fs::write(work.fixture.root.join(APP), format!("{prefix}</script>")).unwrap();
    let id = work.open(APP, cx);
    ready(&work, id, cx);
    select(&work, &prefix, cx);
    work.owner
        .update(cx, |view, cx| assert!(view.trigger_completion(cx)));
    let completed = |server| {
        traffic(&work, server)
            .iter()
            .any(|frame| frame["method"] == "textDocument/completion")
    };
    wait(cx, |_| completed(TYPESCRIPT) || completed(VUE));
    assert!(completed(TYPESCRIPT), "completion went to Vue");
}

#[gpui::test]
fn completion_in_the_template_goes_to_vue(cx: &mut TestAppContext) {
    let work = workbench(cx, true, true);
    let id = work.open(APP, cx);
    ready(&work, id, cx);
    select(&work, "<Hello", cx);
    let mut visual = VisualTestContext::from_window(work.window.into(), cx);
    visual.update(|window, cx| window.simulate_next_frame(cx));
    visual.run_until_parked();
    work.owner
        .update(cx, |view, cx| assert!(view.trigger_completion(cx)));
    wait(cx, |_| bridge_reply(&work, 2).is_some());
    assert_eq!(
        bridge_reply(&work, 2).unwrap()["names"],
        json!(["HelloCard"])
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(8);
    loop {
        visual.update(|window, cx| window.simulate_next_frame(cx));
        visual.run_until_parked();
        if work
            .owner
            .read_with(cx, |view, _| view.json_completion_ready("HelloCard", false))
        {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{}",
            work.owner
                .read_with(cx, |view, _| view.arrange_completion_scene_evidence())
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        !traffic(&work, TYPESCRIPT)
            .iter()
            .any(|frame| frame["method"] == "textDocument/completion")
    );
    assert!(
        traffic(&work, VUE)
            .iter()
            .any(|frame| frame["method"] == "textDocument/completion")
    );
    cx.quit();
}

#[gpui::test]
fn hover_in_a_style_block_goes_to_vue(cx: &mut TestAppContext) {
    let work = workbench(cx, true, true);
    let id = work.open(APP, cx);
    ready(&work, id, cx);
    select(&work, "$acc", cx);
    work.owner
        .update(cx, |view, cx| assert!(view.show_hover(cx)));
    wait(cx, |_| {
        traffic(&work, VUE)
            .iter()
            .any(|frame| frame["method"] == "textDocument/hover")
    });
    assert!(
        !traffic(&work, TYPESCRIPT)
            .iter()
            .any(|frame| frame["method"] == "textDocument/hover")
    );
    cx.quit();
}

#[gpui::test]
fn vue_script_diagnostics_from_typescript_reach_the_store(cx: &mut TestAppContext) {
    let work = workbench(cx, true, true);
    let app = work.fixture.root.join(APP);
    let text = fs::read_to_string(&app)
        .unwrap()
        .replace("</script>", "const broken = FAKE_ERROR\n</script>");
    fs::write(app, text).unwrap();
    let id = work.open(APP, cx);
    ready(&work, id, cx);
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            let doc = view.documents.get(id).unwrap();
            let byte = doc
                .buffer
                .as_ref()
                .unwrap()
                .to_string()
                .find("FAKE_ERROR")
                .unwrap();
            let server = view.typescript_peer().unwrap().server;
            doc.diagnostics
                .entries
                .iter()
                .any(|entry| entry.server == server && entry.range.start == byte)
        })
    });
    cx.quit();
}

#[gpui::test]
fn a_ts_document_is_unaffected_by_the_plugin_option(cx: &mut TestAppContext) {
    let work = workbench(cx, true, true);
    let id = work.open("script.ts", cx);
    wait(cx, |cx| {
        work.owner
            .read_with(cx, |view, _| view.language_server_ready())
    });
    wait(cx, |_| {
        traffic(&work, TYPESCRIPT).iter().any(|frame| {
            frame["method"] == "textDocument/didOpen"
                && frame["params"]["textDocument"]["languageId"] == "typescript"
        })
    });
    work.owner.read_with(cx, |view, _| {
        assert!(view.lsp_attached.contains_key(&id));
        assert!(view.web_lsp.vue_bridge.guests.is_empty());
    });
    cx.quit();
}

#[gpui::test]
fn quit_joins_both_sessions(cx: &mut TestAppContext) {
    let work = workbench(cx, true, true);
    let id = work.open(APP, cx);
    ready(&work, id, cx);
    let vue = work.pid(id, cx);
    let ts = work.owner.read_with(cx, |view, _| {
        view.lsp_status.connection.as_ref().unwrap().process_id as i32
    });
    work.owner.update(cx, |view, cx| view.request_quit(cx));
    cx.quit();
    assert!(!process_group_alive(vue));
    assert!(!process_group_alive(ts));
}

#[gpui::test]
fn marked_template_text_sends_no_completion_until_commit(cx: &mut TestAppContext) {
    let work = workbench(cx, true, true);
    let id = work.open(APP, cx);
    ready(&work, id, cx);
    select(&work, "<Hello", cx);
    let mut visual = VisualTestContext::from_window(work.window.into(), cx);
    visual.update(|window, cx| {
        work.owner.update(cx, |view, cx| {
            view.replace_and_mark_text_in_range(None, "ế", Some(0..1), window, cx);
            assert!(!view.trigger_completion(cx));
        });
    });
    visual.run_until_parked();
    assert!(
        !traffic(&work, VUE)
            .iter()
            .any(|frame| frame["method"] == "textDocument/completion")
    );
    visual.update(|window, cx| {
        work.owner
            .update(cx, |view, cx| view.unmark_text(window, cx))
    });
    wait(cx, |cx| {
        let mut visual = VisualTestContext::from_window(work.window.into(), cx);
        visual.update(|window, cx| window.simulate_next_frame(cx));
        work.owner.read_with(cx, |view, _| {
            view.composition().is_none()
                && view.active_syntax_ready()
                && view.vue_guest_target(id).is_some()
        })
    });
    work.owner
        .update(cx, |view, cx| assert!(view.trigger_completion(cx)));
    wait(cx, |_| {
        traffic(&work, VUE)
            .iter()
            .any(|frame| frame["method"] == "textDocument/completion")
    });
    cx.quit();
}

#[gpui::test]
fn a_missing_vue_plugin_shows_the_feature_limitation(cx: &mut TestAppContext) {
    let work = workbench(cx, true, true);
    fs::remove_file(
        work.fixture
            .root
            .join("node_modules/@vue/typescript-plugin/package.json"),
    )
    .unwrap();
    work.open(APP, cx);
    work.ready(cx);
    work.show_status_menu(cx);
    work.owner.read_with(cx, |view, _| {
        assert!(view.web_lsp.vue_bridge.guests.is_empty());
        assert!(view.menu.as_ref().unwrap().state.levels[0].rows.iter().any(|row| {
            row.label.as_deref() == Some("Completion and diagnostics in .vue files need `@vue/typescript-plugin`")
        }));
    });
    cx.quit();
}

#[gpui::test]
fn typescript_status_and_palette_restart_require_the_vue_plugin(cx: &mut TestAppContext) {
    let work = workbench(cx, true, true);
    fs::remove_file(
        work.fixture
            .root
            .join("node_modules/@vue/typescript-plugin/package.json"),
    )
    .unwrap();
    work.open(APP, cx);
    work.ready(cx);
    wait(cx, |cx| {
        work.owner
            .read_with(cx, |view, _| view.language_server_ready())
    });
    let mut visual = VisualTestContext::from_window(work.window.into(), cx);
    visual.update(|window, cx| {
        window.activate_window();
        work.owner
            .update(cx, |view, cx| view.focus_editor(window, cx));
    });
    visual.run_until_parked();
    let status_visible = visual.debug_bounds("language-server-status").is_some();

    visual.dispatch_action(crate::actions::CommandPalette);
    visual.simulate_input("Restart Language Server");
    let restart_enabled = work.owner.read_with(&visual, |view, _| {
        assert_eq!(view.server_trust(), Some(true));
        assert!(view.settings.vue_language_server);
        assert!(!view.web_lsp.vue_bridge.plugin_loaded);
        assert!(view.action_context().server_restartable);
        let state = &view.popup.as_ref().unwrap().state;
        state
            .filtered
            .iter()
            .map(|row| &state.items[row.index])
            .find(|item| item.text == "Restart Language Server")
            .expect("the palette lists Restart Language Server")
            .enabled
    });
    assert_eq!(
        (status_visible, restart_enabled),
        (false, false),
        "(TypeScript status visibility, palette restart enabled)"
    );
    cx.quit();
}

#[gpui::test]
fn the_vue_status_menu_uses_the_plugin_snapshot_from_launch(cx: &mut TestAppContext) {
    let work = workbench(cx, true, true);
    let modules = work.fixture.root.join("node_modules");
    let server = modules.join("@vue/language-server");
    fs::create_dir_all(&server).unwrap();
    let command = server.join("vue-language-server");
    fs::copy(
        crate::framework_lsp::framework_lsp_tests::fake_server(VUE),
        &command,
    )
    .unwrap();
    let bin = modules.join(".bin/vue-language-server");
    fs::remove_file(&bin).unwrap();
    std::os::unix::fs::symlink(&command, bin).unwrap();
    fs::write(server.join("package.json"), r#"{"version":"3.3.13"}"#).unwrap();
    let id = work.open(APP, cx);
    ready(&work, id, cx);
    fs::remove_file(server.join("package.json")).unwrap();
    fs::remove_file(modules.join("@vue/typescript-plugin/package.json")).unwrap();
    work.show_status_menu(cx);
    work.owner.read_with(cx, |view, _| {
        let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
        assert!(rows.iter().any(|row| {
            row.label.as_deref() == Some(
                "Vue language server 3.3.13 and @vue/typescript-plugin 3.3.14 have different versions",
            )
        }));
        assert!(!rows.iter().any(|row| {
            row.label.as_deref().is_some_and(|label| label.contains("need `@vue/typescript-plugin`"))
        }));
    });
    cx.quit();
}

#[gpui::test]
fn power_save_clears_vue_guest_diagnostics_and_resumes_them(cx: &mut TestAppContext) {
    let work = workbench(cx, true, true);
    let id = work.open(APP, cx);
    ready(&work, id, cx);
    let published = |cx: &TestAppContext| {
        work.owner.read_with(cx, |view, _| {
            let server = view.typescript_peer().unwrap().server;
            view.documents
                .get(id)
                .unwrap()
                .diagnostics
                .entries
                .iter()
                .any(|entry| entry.server == server)
        })
    };
    wait(cx, |cx| published(cx));
    work.owner
        .update(cx, |view, cx| view.set_power_save(true, cx));
    assert!(!published(cx));
    work.owner
        .update(cx, |view, cx| view.set_power_save(false, cx));
    wait(cx, |cx| published(cx));
    cx.quit();
}
