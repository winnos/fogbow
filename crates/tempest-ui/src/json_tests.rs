use crate::{
    foundation::Foundation,
    input::tests::{setup, state},
    state::{
        diagnostics::Severity,
        json::{JSON_SERVER, SchemaStatus},
    },
};
use gpui::{Entity, EntityInputHandler, TestAppContext, VisualTestContext};
use std::{
    path::Path,
    time::{Duration, Instant},
};

pub(crate) fn open_json(
    owner: &Entity<Foundation>,
    visual: &mut VisualTestContext,
    root: &Path,
    name: &str,
    source: &str,
) {
    let path = root.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, source).unwrap();
    owner.update(&mut *visual, |view, cx| view.open_document(path, cx));
    visual.run_until_parked();
}

pub(crate) fn settle(visual: &mut VisualTestContext) {
    visual.run_until_parked();
    visual.executor().advance_clock(Duration::from_millis(150));
    visual.run_until_parked();
}

fn diagnostics(
    owner: &Entity<Foundation>,
    visual: &VisualTestContext,
) -> Vec<crate::state::diagnostics::Diagnostic> {
    owner.read_with(visual, |view, _| {
        view.documents
            .active()
            .unwrap()
            .diagnostics
            .entries
            .as_ref()
            .clone()
    })
}

fn replace_source(owner: &Entity<Foundation>, visual: &mut VisualTestContext, source: &str) {
    visual.simulate_keystrokes("cmd-a");
    owner.update_in(visual, |view, window, cx| {
        view.replace_text_in_range(None, source, window, cx);
    });
    assert_eq!(state(owner, visual).0, source);
}

#[gpui::test]
fn opening_package_json_publishes_schema_diagnostics_to_the_document_store(
    cx: &mut TestAppContext,
) {
    let (temp, owner, mut visual) = setup(cx, b"");
    open_json(
        &owner,
        &mut visual,
        temp.path(),
        "package.json",
        r#"{"name":"tiếng","private":3}"#,
    );
    settle(&mut visual);
    let entries = diagnostics(&owner, &visual);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].server, JSON_SERVER);
    let source = state(&owner, &visual).0;
    assert_eq!(&source[entries[0].range.clone()], "3");
}

#[gpui::test]
fn a_comment_is_an_error_in_json_and_accepted_in_jsonc_and_json5(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, b"");
    for (name, source, errors) in [
        ("data.json", "{\n// comment\n\"a\":1,\n}", 2),
        ("data.jsonc", "{\n// comment\n\"a\":1,\n}", 0),
        ("data.json5", "{\n// comment\na:0x12,\nb:'text',\n}", 0),
    ] {
        open_json(&owner, &mut visual, temp.path(), name, source);
        settle(&mut visual);
        assert_eq!(diagnostics(&owner, &visual).len(), errors, "{name}");
    }
}

#[gpui::test]
fn a_stale_validation_result_is_dropped_after_an_edit(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, b"");
    let (release, gate) = futures::channel::oneshot::channel();
    owner.update(&mut visual, |view, _| view.json.test_gate = Some(gate));
    open_json(
        &owner,
        &mut visual,
        temp.path(),
        "package.json",
        r#"{"private":3}"#,
    );
    settle(&mut visual);
    assert_eq!(owner.read_with(&visual, |view, _| view.json.started), 1);
    replace_source(&owner, &mut visual, r#"{"private":true}"#);
    let _ = release.send(());
    visual.run_until_parked();
    assert!(
        diagnostics(&owner, &visual).is_empty(),
        "stale error published"
    );
    settle(&mut visual);
    assert!(diagnostics(&owner, &visual).is_empty());
    assert_eq!(owner.read_with(&visual, |view, _| view.json.started), 2);
}

#[gpui::test]
fn only_the_latest_version_is_validated_while_typing(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, b"");
    open_json(&owner, &mut visual, temp.path(), "data.json", "{}");
    for _ in 0..3 {
        visual.executor().advance_clock(Duration::from_millis(100));
        visual.simulate_input(" ");
        visual.run_until_parked();
        assert_eq!(owner.read_with(&visual, |view, _| view.json.started), 0);
    }
    settle(&mut visual);
    assert_eq!(owner.read_with(&visual, |view, _| view.json.started), 1);
}

#[gpui::test]
fn typing_is_not_blocked_while_validation_is_pending(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, b"");
    let (release, gate) = futures::channel::oneshot::channel();
    owner.update(&mut visual, |view, _| view.json.test_gate = Some(gate));
    open_json(
        &owner,
        &mut visual,
        temp.path(),
        "package.json",
        r#"{"private":3}"#,
    );
    settle(&mut visual);
    assert_eq!(owner.read_with(&visual, |view, _| view.json.started), 1);
    assert!(diagnostics(&owner, &visual).is_empty());
    visual.simulate_input(" ");
    visual.run_until_parked();
    assert!(state(&owner, &visual).0.starts_with(' '));
    assert!(visual.debug_bounds("status-schema").is_some());
    let _ = release.send(());
    settle(&mut visual);
    assert_eq!(diagnostics(&owner, &visual).len(), 1);
}

#[gpui::test]
fn an_unknown_schema_url_shows_offline_and_never_blocks(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, b"");
    let uri = "https://example.invalid/custom.json";
    open_json(
        &owner,
        &mut visual,
        temp.path(),
        "data.json",
        &format!(r#"{{"$schema":"{uri}"}}"#),
    );
    settle(&mut visual);
    assert_eq!(diagnostics(&owner, &visual)[0].severity, Severity::Info);
    owner.read_with(&visual, |view, _| {
        let id = view.documents.active().unwrap().id;
        assert_eq!(
            view.json_status_for(id),
            Some(&SchemaStatus::Offline {
                name: "custom".into(),
                uri: uri.into()
            })
        );
    });
}

#[gpui::test]
fn an_untrusted_project_refuses_a_schema_path_outside_the_project(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, b"");
    let root = temp.path().join("project");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(temp.path().join("outside.json"), r#"{"type":"string"}"#).unwrap();
    owner.update(&mut visual, |view, cx| view.open_project(root.clone(), cx));
    open_json(
        &owner,
        &mut visual,
        &root,
        "a.json",
        r#"{"$schema":"../outside.json"}"#,
    );
    settle(&mut visual);
    let entries = diagnostics(&owner, &visual);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].severity, Severity::Warning);
    assert!(
        entries[0]
            .message
            .contains("outside the allowed project root")
    );
}

#[gpui::test]
fn vscode_launch_resolves_and_a_local_schema_is_allowed_through_a_symlinked_root(
    cx: &mut TestAppContext,
) {
    let (temp, owner, mut visual) = setup(cx, b"");
    let root = temp.path().join("actual");
    let link = temp.path().join("link");
    std::fs::create_dir(&root).unwrap();
    std::os::unix::fs::symlink(&root, &link).unwrap();
    owner.update(&mut visual, |view, cx| view.open_project(link.clone(), cx));
    open_json(
        &owner,
        &mut visual,
        &link,
        ".vscode/launch.json",
        r#"{"configurations":17}"#,
    );
    settle(&mut visual);
    assert_eq!(
        diagnostics(&owner, &visual)[0].code.as_deref(),
        Some("type")
    );
    std::fs::write(
        root.join("local.json"),
        r#"{"properties":{"count":{"type":"integer"}}}"#,
    )
    .unwrap();
    open_json(
        &owner,
        &mut visual,
        &link,
        "local-data.json",
        r#"{"$schema":"./local.json","count":"bad"}"#,
    );
    settle(&mut visual);
    let entries = diagnostics(&owner, &visual);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].code.as_deref(), Some("type"));
}

#[gpui::test]
fn a_yaml_eslintrc_gets_no_json_diagnostics_and_no_segment(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, b"");
    open_json(
        &owner,
        &mut visual,
        temp.path(),
        ".eslintrc",
        "root: true\nrules: {}\n",
    );
    settle(&mut visual);
    assert!(diagnostics(&owner, &visual).is_empty());
    assert!(visual.debug_bounds("status-schema").is_none());
    replace_source(&owner, &mut visual, r#"{"root":"bad"}"#);
    settle(&mut visual);
    assert_eq!(diagnostics(&owner, &visual).len(), 1);
    assert!(visual.debug_bounds("status-schema").is_some());
}

#[gpui::test]
fn json_text_composed_with_telex_is_validated_only_after_the_mark_commits(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, b"");
    open_json(
        &owner,
        &mut visual,
        temp.path(),
        "package.json",
        "{\"description\":\"\",\n\"private\":3}",
    );
    settle(&mut visual);
    let original = diagnostics(&owner, &visual);
    assert_eq!(original.len(), 1);
    let offset = state(&owner, &visual).0.find("\"\"").unwrap() + 1;
    owner.update_in(&mut visual, |view, window, cx| {
        view.select_at(offset, false, false, cx);
        view.replace_and_mark_text_in_range(None, "tiếng", None, window, cx);
    });
    settle(&mut visual);
    assert_eq!(diagnostics(&owner, &visual), original);
    assert_eq!(owner.read_with(&visual, |view, _| view.json.started), 1);
    owner.update_in(&mut visual, |view, window, cx| {
        view.unmark_text(window, cx);
    });
    settle(&mut visual);
    assert_eq!(
        state(&owner, &visual).0,
        "{\"description\":\"tiếng\",\n\"private\":3}"
    );
    let committed = diagnostics(&owner, &visual);
    assert_eq!(committed.len(), 1);
    assert_eq!(
        committed[0].range.start,
        original[0].range.start + "tiếng".len()
    );
    assert_eq!(owner.read_with(&visual, |view, _| view.json.started), 2);
}

#[gpui::test]
fn json_diagnostics_count_in_the_problems_widget_and_f8_visits_them(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, b"");
    open_json(
        &owner,
        &mut visual,
        temp.path(),
        "package.json",
        "{\n  \"private\": 3\n}",
    );
    settle(&mut visual);
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.problem_counts().errors, 1)
    });
    assert!(visual.debug_bounds("problems-error-count").is_some());
    visual.simulate_keystrokes("f8");
    assert_eq!(
        state(&owner, &visual).1.head,
        diagnostics(&owner, &visual)[0].range.start
    );
}

#[gpui::test]
fn json_diagnostics_survive_a_language_server_batch_and_return_after_a_restart(
    cx: &mut TestAppContext,
) {
    use crate::state::{
        lsp::tests::{Fixture, runtime},
        trust::FolderTrust,
    };
    use tempest_lsp::{
        diagnostics::Batch,
        lifecycle::{Encoding, State},
    };

    cx.executor().allow_parking();
    let fixture = Fixture::new(false);
    let (trust, result) =
        FolderTrust::load(fixture.root.clone(), fixture.temp.path().join("trust")).persist();
    result.unwrap();
    let (_temp, owner, mut visual) = setup(cx, b"");
    owner.update(&mut visual, |view, cx| {
        view.lsp_environment = fixture.environment.clone();
        view.open_project(fixture.root.clone(), cx);
        view.folder_trust = Some(trust);
        view.sync_language_server(cx);
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !owner.read_with(&visual, |view, _| {
        matches!(view.lsp_status.state, Some(State::Ready { .. }))
    }) {
        assert!(
            std::time::Instant::now() < deadline,
            "fake TypeScript server never became ready"
        );
        std::thread::sleep(Duration::from_millis(5));
        visual.run_until_parked();
    }
    open_json(
        &owner,
        &mut visual,
        &fixture.root,
        "package.json",
        r#"{"private":3}"#,
    );
    settle(&mut visual);
    assert_eq!(diagnostics(&owner, &visual).len(), 1);
    owner.update(&mut visual, |view, cx| {
        let id = view.documents.active.unwrap();
        let doc = view.documents.get_mut(id).unwrap();
        let diagnostics = serde_json::from_value(serde_json::json!([{
            "range":{"start":{"line":0,"character":0},"end":{"line":0,"character":1}},
            "severity":2,"message":"a server warning"
        }]))
        .unwrap();
        let batch = Batch {
            server: view.lsp_status.server.unwrap(),
            uri: "file:///package.json".into(),
            version: None,
            diagnostics,
        };
        assert!(doc.diagnostics.receive(
            batch,
            doc.version,
            doc.version,
            doc.buffer.as_ref().unwrap(),
            Encoding::Utf8
        ));
        assert_eq!(doc.diagnostics.entries.len(), 2);
        assert!(view.restart_language_server(cx));
        assert!(
            view.documents
                .active()
                .unwrap()
                .diagnostics
                .entries
                .is_empty()
        );
    });
    settle(&mut visual);
    let entries = diagnostics(&owner, &visual);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].server, JSON_SERVER);
    if let Some(session) = owner.update(&mut visual, |view, _| {
        view.take_language_server_for_shutdown()
    }) {
        runtime().block_on(session.shutdown());
    }
}

#[gpui::test]
fn the_json_scenes_are_ready_and_paint_in_both_themes(cx: &mut TestAppContext) {
    use crate::{
        json_scenes::fixture,
        state::{scenes::JsonScene, theme::Appearance},
        theme_adapter::ThemeAdapter,
    };

    for appearance in [Appearance::Dark, Appearance::Light] {
        for (kind, error_count) in [
            (JsonScene::Diagnostics, 2),
            (JsonScene::StrictComment, 2),
            (JsonScene::JsoncComments, 0),
            (JsonScene::Json5Highlight, 0),
            (JsonScene::Offline, 0),
        ] {
            let (temp, owner, mut visual) = setup(cx, b"");
            visual.update(|_, app| app.set_global(ThemeAdapter::new(appearance)));
            let root = temp.path().canonicalize().unwrap();
            let (name, source) = fixture(kind);
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, source).unwrap();
            owner.update_in(&mut visual, |view, window, cx| {
                view.arrange_json_scene(kind, &root, window, cx)
            });
            settle(&mut visual);
            assert!(
                owner.read_with(&visual, |view, _| view.json_scene_ready(kind)),
                "{kind:?} in {appearance:?}"
            );
            assert!(visual.debug_bounds("status-schema").is_some());
            owner.read_with(&visual, |view, _| {
                assert_eq!(view.problem_counts().errors, error_count)
            });
            assert_eq!(
                visual.debug_bounds("problems-error-count").is_some(),
                error_count > 0
            );
        }
    }
}

#[gpui::test]
fn a_frame_renders_when_schema_mappings_and_trust_change_during_validation(
    cx: &mut TestAppContext,
) {
    use crate::state::{settings, trust::FolderTrust};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    };
    use tempest_json::bundled_by_name;

    let (temp, owner, mut visual) = setup(cx, b"");
    let root = temp.path().canonicalize().unwrap();
    let (trusted, result) = FolderTrust::load(root.clone(), root.join("trusted")).persist();
    result.unwrap();
    let mut untrusted = FolderTrust::load(root.clone(), root.join("untrusted"));
    untrusted.dont_trust();
    owner.update(&mut visual, |view, cx| {
        view.close_document(1, cx);
        view.open_project(root.clone(), cx);
        view.folder_trust = Some(trusted);
    });
    open_json(&owner, &mut visual, &root, "package.json", "{}");
    settle(&mut visual);
    owner.read_with(&visual, |view, _| {
        let id = view.documents.active().unwrap().id;
        assert!(view.json_schema_for(id).is_some());
        assert!(view.tooltips.content_for("status-schema").is_some());
    });

    let (run, gate) = futures::channel::oneshot::channel();
    owner.update(&mut visual, |view, _| view.json.test_gate = Some(gate));
    visual.simulate_input(" ");
    settle(&mut visual);
    let worker = owner.read_with(&visual, |view, _| {
        assert_eq!(view.json.started, 2);
        view.json_resolver_for_test()
    });
    let (locked, lock_ready) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let parked = Arc::new(AtomicBool::new(false));
    let parked_worker = parked.clone();
    let lock_thread = std::thread::spawn(move || {
        let _guard = worker.lock().unwrap();
        parked_worker.store(true, Ordering::Release);
        locked.send(()).unwrap();
        let _ = wait.recv_timeout(Duration::from_secs(10));
        parked_worker.store(false, Ordering::Release);
    });
    lock_ready.recv().unwrap();
    let tsconfig = bundled_by_name("tsconfig").unwrap().uri;
    owner.update(&mut visual, |view, cx| {
        view.folder_trust = Some(untrusted);
        let source = r#"{"json.schemas":{"package.json":"tsconfig"}}"#;
        view.apply_settings(settings::load(&view.settings, Some(source)), cx);
    });
    visual.run_until_parked();
    assert!(parked.load(Ordering::Acquire));
    assert!(visual.debug_bounds("status-schema").is_some());
    owner.read_with(&visual, |view, _| {
        let id = view.documents.active().unwrap().id;
        assert_eq!(view.server_trust(), Some(false));
        assert!(view.json_schema_for(id).is_none());
        assert!(
            view.tooltips.content_for("status-schema").is_none(),
            "the changed state did not render"
        );
    });

    release.send(()).unwrap();
    lock_thread.join().unwrap();
    let _ = run.send(());
    settle(&mut visual);
    owner.read_with(&visual, |view, _| {
        assert_eq!(
            view.tooltips.content_for("status-schema").unwrap().lines(),
            [format!("{tsconfig}\nfrom settings: json.schemas")]
        );
    });
}

fn active_status(owner: &Entity<Foundation>, visual: &VisualTestContext) -> SchemaStatus {
    owner.read_with(visual, |view, _| {
        view.json_status_for(view.documents.active().unwrap().id)
            .unwrap()
            .clone()
    })
}

fn set_config_directory(
    owner: &Entity<Foundation>,
    visual: &mut VisualTestContext,
    directory: &Path,
) {
    owner.update(visual, |view, cx| {
        view.config_directory = Some(directory.to_owned());
        view.config_comment_paths = Some(tempest_syntax::CommentConfigPaths::resolve(directory));
        cx.notify();
    });
}

#[gpui::test]
fn changing_json_schemas_re_resolves_open_documents(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, b"");
    let root = temp.path().canonicalize().unwrap();
    for name in ["app.json", "data.json"] {
        open_json(&owner, &mut visual, &root, name, r#"{"private":3}"#);
    }
    settle(&mut visual);
    assert_eq!(active_status(&owner, &visual), SchemaStatus::None);
    assert!(diagnostics(&owner, &visual).is_empty());

    for (source, label, errors) in [
        (
            Some(r#"{"json.schemas":{"*.json":"package"}}"#),
            "package",
            1,
        ),
        (None, "No schema", 0),
    ] {
        owner.update(&mut visual, |view, cx| {
            view.apply_settings(crate::state::settings::load(&view.settings, source), cx);
        });
        settle(&mut visual);
        owner.read_with(&visual, |view, _| {
            for doc in view
                .documents
                .tabs
                .iter()
                .filter(|doc| doc.path.extension().is_some_and(|ext| ext == "json"))
            {
                assert!(view.json_validation_ready(doc.id));
                assert_eq!(view.json_status_for(doc.id).unwrap().label(), label);
                assert_eq!(
                    doc.diagnostics
                        .entries
                        .iter()
                        .filter(|entry| entry.server == JSON_SERVER)
                        .count(),
                    errors
                );
            }
        });
    }
}

#[gpui::test]
fn tempest_settings_and_keymap_use_the_generated_schemas_by_exact_path(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, b"");
    let root = temp.path().canonicalize().unwrap();
    let config = root.join("config");
    std::fs::create_dir(&config).unwrap();
    set_config_directory(&owner, &mut visual, &config);

    for (settings, file, label, uri) in [
        (
            true,
            "settings.json",
            "Tempest settings",
            "tempest://schemas/settings",
        ),
        (
            false,
            "keymap.json",
            "Tempest keymap",
            "tempest://schemas/keymap",
        ),
    ] {
        visual.update(|window, cx| {
            if settings {
                window.dispatch_action(Box::new(crate::actions::Settings), cx);
            } else {
                window.dispatch_action(Box::new(crate::actions::KeyboardShortcuts), cx);
            }
        });
        settle(&mut visual);
        let path = config.join(file);
        let default = std::fs::read_to_string(&path).unwrap();
        if settings {
            crate::state::settings::load(&Default::default(), Some(&default)).unwrap();
        } else {
            crate::state::keymap::load(&Default::default(), Some(&default)).unwrap();
        }
        owner.read_with(&visual, |view, _| {
            let doc = view.documents.active().unwrap();
            assert_eq!(doc.path, path);
            let (id, schemas) = view
                .json_schema_for(doc.id)
                .expect("generated schema for user config");
            assert_eq!(schemas.lookup(uri), Some(id));
        });
        assert!(diagnostics(&owner, &visual).is_empty(), "{file}");
        assert_eq!(active_status(&owner, &visual).label(), label);

        open_json(
            &owner,
            &mut visual,
            &root,
            file,
            if settings { "{}" } else { "[]" },
        );
        settle(&mut visual);
        assert_eq!(active_status(&owner, &visual), SchemaStatus::None, "{file}");
    }
}

#[gpui::test]
fn an_unknown_setting_key_is_flagged_by_the_generated_schema(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, b"");
    let root = temp.path().canonicalize().unwrap();
    let config = root.join("config");
    std::fs::create_dir(&config).unwrap();
    let target = root.join("user-prefs.jsonc");
    std::fs::write(&target, r#"{"unknown":true}"#).unwrap();
    std::os::unix::fs::symlink(&target, config.join("settings.json")).unwrap();
    set_config_directory(&owner, &mut visual, &config);

    open_json(
        &owner,
        &mut visual,
        &root,
        "user-prefs.jsonc",
        r#"{"unknown":true}"#,
    );
    settle(&mut visual);
    let entries = diagnostics(&owner, &visual);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].code.as_deref(), Some("additionalProperties"));
    assert!(entries[0].message.contains("unknown"));
}

#[gpui::test]
fn the_mapping_scenes_are_ready_and_paint_in_both_themes(cx: &mut TestAppContext) {
    use crate::{
        json_scenes::fixture,
        state::{scenes::JsonScene, theme::Appearance},
        theme_adapter::ThemeAdapter,
    };

    for appearance in [Appearance::Dark, Appearance::Light] {
        for (scene, label) in [
            (JsonScene::SchemaMapped, "package"),
            (JsonScene::SettingsSchema, "Tempest settings"),
        ] {
            let (temp, owner, mut visual) = setup(cx, b"");
            let root = temp.path().canonicalize().unwrap();
            visual.update(|_, cx| cx.set_global(ThemeAdapter::new(appearance)));
            let (name, source) = fixture(scene);
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, source).unwrap();
            owner.update_in(&mut visual, |view, window, cx| {
                view.arrange_json_scene(scene, &root, window, cx)
            });
            settle(&mut visual);
            assert!(
                owner.read_with(&visual, |view, _| view.json_scene_ready(scene)),
                "{scene:?} in {appearance:?}"
            );
            assert_eq!(diagnostics(&owner, &visual).len(), 1);
            let status = active_status(&owner, &visual);
            assert_eq!(status.label(), label);
            if scene == JsonScene::SchemaMapped {
                assert!(
                    status
                        .tooltip()
                        .unwrap()
                        .ends_with("from settings: json.schemas")
                );
            }
            assert!(visual.debug_bounds("status-schema").is_some());
            assert!(visual.debug_bounds("problems-error-count").is_some());
        }
    }
}

pub(crate) fn schema_editor(
    cx: &mut TestAppContext,
    name: &str,
    source: &str,
) -> (tempfile::TempDir, Entity<Foundation>, VisualTestContext) {
    cx.executor().allow_parking();
    let (temp, owner, mut visual) = setup(cx, b"");
    std::fs::write(
        temp.path().join("schema.json"),
        r#"{
          "type": "object",
          "properties": {
            "mode": {
              "enum": ["fast", "safe"],
              "description": "Plain mode description",
              "markdownDescription": "Select **execution mode**.",
              "deprecated": true
            },
            "enabled": { "type": "boolean", "description": "Enable the feature." }
          }
        }"#,
    )
    .unwrap();
    let (offset, source) = source.find('|').map_or((0, source.to_owned()), |offset| {
        (offset, source.replacen('|', "", 1))
    });
    let root = temp.path().canonicalize().unwrap();
    open_json(&owner, &mut visual, &root, name, &source);
    visual.update(|window, _| window.activate_window());
    owner.update_in(&mut visual, |view, window, cx| {
        view.focus_editor(window, cx);
        view.select_at(offset, false, false, cx);
    });
    settle(&mut visual);
    owner.read_with(&visual, |view, _| assert!(view.lsp_session.is_none()));
    (temp, owner, visual)
}

pub(crate) fn wait_for_json_ui(
    visual: &mut VisualTestContext,
    ready: impl Fn(&mut VisualTestContext) -> bool,
) -> bool {
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        visual.update(|window, cx| window.simulate_next_frame(cx));
        visual.run_until_parked();
        if ready(visual) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        // The shared Markdown queue works on its own thread.
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[gpui::test]
fn the_completion_and_hover_scenes_are_ready_and_paint_in_both_themes(cx: &mut TestAppContext) {
    use crate::{
        json_scenes::fixture,
        state::{scenes::JsonScene, theme::Appearance},
        theme_adapter::ThemeAdapter,
    };

    cx.executor().allow_parking();
    for appearance in [Appearance::Dark, Appearance::Light] {
        for (scene, selector) in [
            (JsonScene::CompletionKeys, "completion-documentation"),
            (JsonScene::CompletionValues, "completion-popup"),
            (JsonScene::Hover, "hover-documentation"),
        ] {
            let (temp, owner, mut visual) = setup(cx, b"");
            let root = temp.path().canonicalize().unwrap();
            visual.update(|window, app| {
                window.activate_window();
                app.set_global(ThemeAdapter::new(appearance));
            });
            let (name, source) = fixture(scene);
            std::fs::write(root.join(name), source).unwrap();
            owner.update_in(&mut visual, |view, window, cx| {
                view.arrange_json_scene(scene, &root, window, cx);
            });
            settle(&mut visual);
            owner.update_in(&mut visual, |view, window, cx| {
                view.arrange_json_scene(scene, &root, window, cx);
            });
            assert!(
                wait_for_json_ui(&mut visual, |visual| owner
                    .read_with(visual, |view, _| view.json_scene_ready(scene))),
                "{scene:?} in {appearance:?}"
            );
            assert!(visual.debug_bounds(selector).is_some(), "{selector}");
        }
    }
}

#[gpui::test]
fn json_completion_and_hover_use_snapshots_while_the_resolver_is_locked(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = schema_editor(
        cx,
        "config.json",
        r#"{"$schema":"schema.json", "mo|de": "fast"}"#,
    );
    let worker = owner.read_with(&visual, |view, _| view.json_resolver_for_test());
    let (locked, wait_for_lock) = std::sync::mpsc::channel();
    let (release, wait_for_release) = std::sync::mpsc::channel();
    let holder = std::thread::spawn(move || {
        let _guard = worker.lock().unwrap();
        locked.send(()).unwrap();
        // A regression may wait on the resolver. Release the lock and fail instead of hanging.
        wait_for_release
            .recv_timeout(Duration::from_secs(5))
            .is_ok()
    });
    wait_for_lock.recv_timeout(Duration::from_secs(5)).unwrap();

    visual.simulate_keystrokes("ctrl-space");
    let completed = wait_for_json_ui(&mut visual, |visual| {
        visual.debug_bounds("completion-documentation").is_some()
    });
    visual.simulate_keystrokes("escape f1");
    let hovered = wait_for_json_ui(&mut visual, |visual| {
        visual.debug_bounds("hover-documentation").is_some()
    });

    let _ = release.send(());
    assert!(holder.join().unwrap(), "editor waited for the resolver");
    assert!(
        completed,
        "completion should paint while the resolver is locked"
    );
    assert!(hovered, "hover should paint while the resolver is locked");
}

#[gpui::test]
fn oversized_json_offers_neither_completion_nor_hover(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = schema_editor(
        cx,
        "config.json",
        r#"{"$schema":"schema.json", "mo|de":"fast"}"#,
    );
    owner.update_in(&mut visual, |view, window, cx| {
        let doc = view.documents.active().unwrap();
        assert!(view.json_schema_for(doc.id).is_some());
        let caret = doc.selections.selections[0].head;
        let buffer = doc.buffer.as_ref().unwrap();
        let end = buffer.byte_to_utf16_offset(buffer.len_bytes());
        let limit = crate::state::json::SCHEMA_SIZE_LIMIT;
        view.replace_text_in_range(Some(end..end), &" ".repeat(limit), window, cx);
        view.select_at(caret, false, false, cx);
        let doc = view.documents.active().unwrap();
        assert!(doc.buffer.as_ref().unwrap().len_bytes() > limit);
        assert!(!view.json_validation_ready(doc.id));
        assert!(!view.trigger_completion(cx));
        assert!(!view.show_hover(cx));
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("completion-popup").is_none());
    assert!(visual.debug_bounds("hover-documentation").is_none());
}

#[gpui::test]
fn the_schema_status_is_project_relative_through_a_tmp_symlink_root(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, b"");
    let temporary = tempfile::Builder::new()
        .prefix("tempest-json-link-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = temporary.path().to_owned();
    assert_ne!(
        root.canonicalize().unwrap(),
        root,
        "/tmp should be a symlinked root"
    );
    owner.update(&mut visual, |view, cx| view.open_project(root.clone(), cx));
    open_json(
        &owner,
        &mut visual,
        &root,
        ".vscode/launch.json",
        r#"{"configurations":[]}"#,
    );
    settle(&mut visual);
    assert_eq!(
        active_status(&owner, &visual),
        SchemaStatus::Resolved {
            name: "vscode-launch".into(),
            uri: "tempest://schemas/vscode-launch.json".into(),
            source: tempest_json::SchemaSource::Catalogue,
        }
    );
    assert!(visual.debug_bounds("status-schema").is_some());

    std::fs::create_dir_all(root.join("schemas")).unwrap();
    std::fs::write(
        root.join("schemas/app.schema.json"),
        r#"{"properties":{"port":{"type":"integer"}}}"#,
    )
    .unwrap();
    open_json(
        &owner,
        &mut visual,
        &root,
        "config/app.json",
        r#"{"$schema":"../schemas/app.schema.json","port":"x"}"#,
    );
    settle(&mut visual);
    let status = active_status(&owner, &visual);
    assert_eq!(status.label(), "app.schema");
    assert_eq!(
        status.tooltip().as_deref(),
        Some("../schemas/app.schema.json\nfrom $schema")
    );
    let entries = diagnostics(&owner, &visual);
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(entries[0].code.as_deref(), Some("type"));
}

#[gpui::test]
fn a_syntax_error_is_reported_in_every_dialect_chosen_by_file_name(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, b"");
    for (name, source, broken) in [
        // The dialect follows the file name, not only the extension.
        (
            "tsconfig.json",
            "{\n// comment\n\"compilerOptions\": {},\n}",
            false,
        ),
        (
            ".vscode/settings.json",
            "{\n/* block */\n\"a\": 1,\n}",
            false,
        ),
        ("trailing.json", "{\n\"a\": 1,\n}", true),
        ("missing-colon.json", "{\"a\" 1}", true),
        ("missing-colon.jsonc", "{\n// comment\n\"a\" 1\n}", true),
        (
            "missing-comma.json5",
            "{\n// comment\na: 0x12,\nb: 'text'\nc: 2\n}",
            true,
        ),
    ] {
        open_json(&owner, &mut visual, temp.path(), name, source);
        settle(&mut visual);
        let entries = diagnostics(&owner, &visual);
        let errors = entries
            .iter()
            .filter(|entry| entry.severity == Severity::Error && entry.server == JSON_SERVER)
            .count();
        assert_eq!(errors > 0, broken, "{name}: {source:?} -> {entries:?}");
        assert!(
            broken
                || entries
                    .iter()
                    .all(|entry| entry.severity != Severity::Error),
            "{name}: {entries:?}"
        );
    }
}

#[gpui::test]
fn changing_the_document_schema_hides_stale_completion_and_hover(cx: &mut TestAppContext) {
    let source_a = r#"{"$schema":"schema.json", "mode": "fast", "|"}"#;
    let source_b = r#"{"$schema":"other.json", "mode": "fast", ""}"#;
    let (temp, owner, mut visual) = schema_editor(cx, "config.json", source_a);
    std::fs::write(
        temp.path().join("other.json"),
        r#"{"properties":{"replacement":{"type":"boolean"}}}"#,
    )
    .unwrap();
    let query = |visual: &VisualTestContext| {
        owner.read_with(visual, |view, _| {
            let doc = view.documents.active().unwrap();
            view.json_schema_query(doc.id).unwrap()
        })
    };
    let labels = |visual: &VisualTestContext, offset| {
        query(visual)
            .complete(offset, 0)
            .items
            .into_iter()
            .map(|item| item.payload.label)
            .collect::<Vec<_>>()
    };
    assert_eq!(labels(&visual, source_a.find('|').unwrap()), ["enabled"]);
    assert!(
        query(&visual)
            .hover(source_a.find("mode").unwrap())
            .is_some()
    );

    let (release, gate) = futures::channel::oneshot::channel();
    owner.update(&mut visual, |view, _| view.json.test_gate = Some(gate));
    replace_source(&owner, &mut visual, source_b);
    settle(&mut visual);
    owner.read_with(&visual, |view, _| {
        assert!(!view.json_validation_ready(view.documents.active().unwrap().id));
    });
    let offset = source_b.rfind('"').unwrap();
    assert!(labels(&visual, offset).is_empty());
    assert!(
        query(&visual)
            .hover(source_b.find("mode").unwrap())
            .is_none()
    );

    release.send(()).unwrap();
    visual.run_until_parked();
    assert_eq!(labels(&visual, offset), ["replacement"]);
}

#[test]
fn the_reserved_json_and_eslint_server_ids_differ() {
    assert_ne!(JSON_SERVER, crate::eslint::ESLINT_SERVER);
}

#[gpui::test]
fn json_schema_errors_list_in_both_problems_tabs_with_a_project_relative_path(
    cx: &mut TestAppContext,
) {
    use crate::state::problems_window::{ProblemNode, Tab};

    let (_temp, owner, mut visual) = setup(cx, b"");
    let temporary = tempfile::Builder::new()
        .prefix("tempest-json-problems-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = temporary.path().to_owned();
    assert_ne!(root.canonicalize().unwrap(), root);
    owner.update(&mut visual, |view, cx| view.open_project(root.clone(), cx));
    open_json(
        &owner,
        &mut visual,
        &root,
        "app/package.json",
        r#"{"name":"tiếng","private":3}"#,
    );
    settle(&mut visual);
    visual.simulate_keystrokes("cmd-6");
    visual.run_until_parked();
    let rows = |visual: &VisualTestContext| {
        owner.read_with(visual, |view, _| {
            let tree = view.problems_window.model.tree();
            tree.rows()
                .iter()
                .map(|row| match tree.get(&row.key).unwrap() {
                    ProblemNode::File { label, .. } => format!("file {label}"),
                    ProblemNode::Problem(problem) => {
                        assert_eq!(problem.diagnostic.server, JSON_SERVER);
                        format!("problem {:?}", problem.diagnostic.severity)
                    }
                    ProblemNode::Compiler(_) => "compiler".into(),
                })
                .collect::<Vec<_>>()
        })
    };
    owner.read_with(&visual, |view, _| {
        assert!(view.problems_window_showing());
        assert_eq!(view.problems_window.model.tab, Tab::File);
    });
    assert_eq!(rows(&visual).len(), 1, "{:?}", rows(&visual));
    assert!(rows(&visual)[0].starts_with("problem "));
    assert!(visual.debug_bounds("problems-row-0").is_some());
    assert!(visual.debug_bounds("problems-waiting").is_none());

    owner.update(&mut visual, |view, cx| {
        view.problems_window.model.tab = Tab::Project;
        cx.notify();
    });
    visual.run_until_parked();
    let project = rows(&visual);
    assert_eq!(project.len(), 2, "{project:?}");
    assert_eq!(project[0], "file app/package.json");
    assert!(project[1].starts_with("problem "));
    assert!(visual.debug_bounds("problems-row-1").is_some());
}
