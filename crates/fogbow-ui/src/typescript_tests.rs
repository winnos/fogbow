use crate::{
    foundation::{Foundation, read_settings},
    input::tests::setup,
    state::{
        lsp::tests::{Fixture, assert_process_groups_stopped, process_group_alive, runtime},
        scenes::Step,
        settings::Settings,
        theme::Appearance,
        trust::FolderTrust,
        typescript,
    },
    theme_adapter::ThemeAdapter,
};
use fogbow_lsp::lifecycle::{ServerId, State};
use gpui::{Entity, TestAppContext, VisualTestContext};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const PROJECT_TSDK: &str = "node_modules/typescript/lib";

fn install_tsdk(root: &Path, version: &str) -> PathBuf {
    let lib = root.join(PROJECT_TSDK);
    fs::create_dir_all(&lib).unwrap();
    fs::write(lib.join("tsserver.js"), "").unwrap();
    fs::write(
        lib.parent().unwrap().join("package.json"),
        serde_json::json!({"version":version}).to_string(),
    )
    .unwrap();
    lib
}

#[test]
fn the_picker_lists_automatic_project_and_server_typescript_with_versions() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ts-sample");
    let path = crate::state::lsp::Environment::default().path;
    let rows = typescript::rows(Some(&root), true, &path, PROJECT_TSDK);
    assert_eq!(
        rows.iter()
            .map(|row| row.item.text.as_str())
            .collect::<Vec<_>>(),
        ["Automatic", "Project", "Language server’s TypeScript",]
    );
    assert_eq!(
        rows[1].metadata.as_deref(),
        Some("node_modules/typescript (5.9.3)")
    );
    assert_eq!(rows[2].metadata.as_deref(), Some("5.9.3"));
    assert_eq!(rows.iter().position(|row| row.current), Some(1));
    assert_eq!(rows.iter().filter(|row| row.current).count(), 1);
    let custom = typescript::rows(Some(&root), true, &path, "~/other sdk/lib");
    let row = custom.last().unwrap();
    assert!(row.current);
    assert_eq!(row.item.text, "Current setting (~/other sdk/lib)");
}

#[test]
fn the_project_row_is_disabled_in_an_untrusted_folder() {
    let temp = tempfile::tempdir().unwrap();
    install_tsdk(temp.path(), "5.9.3");
    let rows = typescript::rows(Some(temp.path()), false, "".as_ref(), "");
    assert!(rows[0].current);
    assert!(!rows[1].item.enabled);
    assert_eq!(rows[1].reason, Some("Requires a trusted folder"));
}

#[test]
fn the_project_row_writes_a_relative_tsdk() {
    let temp = tempfile::tempdir().unwrap();
    let lib = install_tsdk(temp.path(), "5.9.3");
    let rows = typescript::rows(Some(temp.path()), true, "".as_ref(), "");
    assert_eq!(
        rows[1].tsdk,
        lib.strip_prefix(temp.path()).unwrap().to_str().unwrap()
    );
    assert!(Path::new(&rows[1].tsdk).is_relative());
}

#[test]
fn the_picker_omits_project_typescript_without_a_server_entrypoint() {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir_all(temp.path().join(PROJECT_TSDK)).unwrap();
    let rows = typescript::rows(Some(temp.path()), true, "".as_ref(), "");
    assert!(rows.iter().all(|row| row.tsdk != PROJECT_TSDK));
}

#[gpui::test]
fn trusted_typescript_picker_scene_becomes_ready(cx: &mut TestAppContext) {
    assert_picker_scene_ready(cx, Step::TypeScriptPicker);
}

#[gpui::test]
fn untrusted_typescript_picker_scene_becomes_ready(cx: &mut TestAppContext) {
    assert_picker_scene_ready(cx, Step::TypeScriptPickerUntrusted);
}

fn assert_picker_scene_ready(cx: &mut TestAppContext, step: Step) {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ts-sample");
    let trusted = step == Step::TypeScriptPicker;
    let root = if trusted {
        fixture.clone()
    } else {
        install_tsdk(temp.path(), "5.9.3");
        temp.path().to_owned()
    };
    let mut trust = FolderTrust::load(root.clone(), temp.path().join("trust"));
    if trusted {
        let (persisted, result) = trust.persist();
        result.unwrap();
        trust = persisted;
    } else {
        trust.dont_trust();
    }
    cx.update(|app| {
        gpui_component::init(app);
        app.set_global(ThemeAdapter::new(Appearance::Dark));
    });
    let window = cx.add_window(Foundation::new);
    let owner = window.root(cx).unwrap();
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    owner.update(&mut visual, |view, _| {
        let path = std::env::join_paths(
            std::iter::once(fixture.join("node_modules/.bin"))
                .chain(std::env::split_paths(&view.lsp_environment.path)),
        )
        .unwrap();
        view.project_root = Some(root);
        view.folder_trust = Some(trust);
        view.lsp_environment.path = path;
        // Seed the reported version to exercise arrangement without launching a server.
        view.lsp_status.typescript = Some(("5.9.3".into(), "workspace".into()));
        if trusted {
            view.settings.typescript_tsdk = PROJECT_TSDK.into();
        }
    });
    let arrange = |visual: &mut VisualTestContext| {
        visual.update(|window, app| {
            owner.update(app, |view, cx| {
                view.arrange_workbench_scene(step, window, cx)
            })
        })
    };
    assert!(!arrange(&mut visual), "picker rows are still loading");
    wait(&owner, &mut visual, Foundation::picker_ready);
    owner.read_with(&visual, |view, _| {
        assert!(view.language_server_process_id().is_none());
        let rows = view.popup.as_ref().unwrap().typescript.as_ref().unwrap();
        assert_eq!(rows.len(), 3, "Automatic, Project and launcher SDK");
    });
    assert!(arrange(&mut visual), "{step:?} should be ready");
}

#[gpui::test]
fn the_status_tooltip_distinguishes_relative_and_external_tsdk(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, b"const n = 1;");
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("root");
    fs::create_dir(&root).unwrap();
    let external = install_tsdk(temp.path(), "5.9.3");
    let local = install_tsdk(&root, "5.9.3");
    owner.update(&mut visual, |view, _| {
        view.project_root = Some(root.clone());
        let mut trust = crate::state::trust::FolderTrust::load(root, temp.path().join("trust"));
        trust.dont_trust();
        view.folder_trust = Some(trust);
        view.settings.typescript_tsdk = external.display().to_string();
        assert_eq!(view.typescript_status_tooltip(), None);
        view.settings.typescript_tsdk = local.display().to_string();
        assert!(
            view.typescript_status_tooltip()
                .unwrap()
                .contains("trusted folder")
        );
        view.settings.typescript_tsdk = PROJECT_TSDK.into();
        assert!(
            view.typescript_status_tooltip()
                .unwrap()
                .contains("trusted folder")
        );
    });
}

fn with_server(
    cx: &mut TestAppContext,
    fixture: &Fixture,
    run: impl FnOnce(&Entity<Foundation>, &mut VisualTestContext),
) {
    let (_temp, owner, mut visual) = setup(cx, b"const n = 1;");
    visual.executor().allow_parking();
    let trust_dir = fixture.temp.path().join("trust");
    fogbow_project::TrustStore::load(trust_dir.clone())
        .trust(&fixture.root)
        .unwrap();
    let trust = crate::state::trust::FolderTrust::load(fixture.root.clone(), trust_dir);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        owner.update(&mut visual, |view, cx| {
            view.config_directory = Some(fixture.temp.path().to_owned());
            view.lsp_environment = fixture.environment.clone();
            view.open_project(fixture.root.clone(), cx);
            view.folder_trust = Some(trust);
            view.sync_language_server(cx);
            cx.notify();
        });
        run(&owner, &mut visual);
    }));
    if let Some(session) = owner.update(&mut visual, |view, _| {
        view.take_language_server_for_shutdown()
    }) {
        runtime().block_on(session.shutdown());
    }
    visual.run_until_parked();
    let pids = fixture.pids();
    assert_process_groups_stopped(&pids);
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
    assert!(
        !pids.is_empty(),
        "the fixture did not record a server launch"
    );
}

fn wait(
    owner: &Entity<Foundation>,
    visual: &mut VisualTestContext,
    check: impl Fn(&Foundation) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        visual.run_until_parked();
        if owner.read_with(visual, |view, _| check(view)) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the TypeScript picker or server did not settle"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn apply_tsdk(view: &mut Foundation, value: &str, cx: &mut gpui::Context<Foundation>) {
    view.apply_settings(
        Ok(Settings {
            typescript_tsdk: value.into(),
            ..view.settings.clone()
        }),
        cx,
    );
}

#[gpui::test]
fn choosing_a_row_writes_the_setting_and_restarts_the_server_once(cx: &mut TestAppContext) {
    let fixture = Fixture::new(false);
    let tsserver = install_tsdk(&fixture.root, "5.9.3").join("tsserver.js");
    fixture.report_typescript_version();
    let settings = fixture.temp.path().join("settings.json");
    fs::write(
        &settings,
        "{\n  // keep this comment\n  \"editor.tabSize\": 2,\n}\n",
    )
    .unwrap();
    with_server(cx, &fixture, |owner, visual| {
        wait(owner, visual, |view| view.lsp_status.typescript.is_some());
        let old = owner.read_with(visual, |view, _| view.language_server_process_id().unwrap());
        visual.simulate_keystrokes("cmd-shift-p");
        visual.simulate_input("Select TypeScript Version");
        visual.simulate_keystrokes("enter");
        visual.run_until_parked();
        visual.update(|window, app| window.simulate_next_frame(app));
        wait(owner, visual, |view| {
            view.popup
                .as_ref()
                .is_some_and(|popup| popup.typescript.is_some())
                && view.picker_ready()
        });
        visual.simulate_keystrokes("down enter");
        wait(owner, visual, |view| {
            view.language_server_process_id()
                .is_some_and(|pid| pid != old)
                && !view.lsp_restart_running
        });
        assert!(!process_group_alive(old as libc::pid_t));
        let source = fs::read_to_string(&settings).unwrap();
        assert!(source.contains("\"typescript.tsdk\": \"node_modules/typescript/lib\""));
        assert!(source.contains("  // keep this comment\n  \"editor.tabSize\": 2,"));
        owner.update(visual, |view, cx| {
            view.apply_settings(read_settings(fixture.temp.path()), cx)
        });
        visual.run_until_parked();
        assert_eq!(fixture.pids().len(), 2);
        let messages = fixture.messages();
        let paths = messages
            .iter()
            .filter(|m| m["method"] == "initialize")
            .map(|m| &m["params"]["initializationOptions"]["tsserver"]["path"])
            .collect::<Vec<_>>();
        assert_eq!(
            paths,
            [
                &serde_json::Value::Null,
                &serde_json::json!(tsserver.canonicalize().unwrap())
            ]
        );
    });
}

#[gpui::test]
fn a_change_while_the_server_is_starting_restarts_when_it_is_ready(cx: &mut TestAppContext) {
    let fixture = Fixture::new(false);
    install_tsdk(&fixture.root, "5.9.3");
    let gate = fixture.log.with_extension("jsonl.release");
    let source = fs::read_to_string(&fixture.server).unwrap().replace(
        "    if method == 'initialize':",
        "    if method == 'initialize':\n        import time\n        while not os.path.exists(log + '.release'): time.sleep(0.01)",
    );
    fs::write(&fixture.server, source).unwrap();
    with_server(cx, &fixture, |owner, visual| {
        owner.update(visual, |view, cx| {
            assert!(matches!(view.lsp_status.state, Some(State::Starting)));
            apply_tsdk(view, PROJECT_TSDK, cx);
            assert!(view.lsp_tsdk_restart_pending);
        });
        fs::write(gate, "").unwrap();
        wait(owner, visual, |view| {
            view.language_server_ready() && !view.lsp_tsdk_restart_pending
        });
        assert_eq!(fixture.pids().len(), 2);
    });
}

#[gpui::test]
fn fixing_an_invalid_tsdk_restarts_the_server(cx: &mut TestAppContext) {
    let fixture = Fixture::new(false);
    install_tsdk(&fixture.root, "5.9.3");
    let missing = fixture.temp.path().join("missing");
    with_server(cx, &fixture, |owner, visual| {
        wait(owner, visual, Foundation::language_server_ready);
        let old = owner.read_with(visual, |view, _| view.language_server_process_id().unwrap());
        owner.update(visual, |view, cx| {
            apply_tsdk(view, missing.to_str().unwrap(), cx);
            assert!(view.lsp_restart_running);
            apply_tsdk(view, PROJECT_TSDK, cx);
            assert!(view.lsp_tsdk_restart_pending);
        });
        wait(owner, visual, |view| {
            view.language_server_process_id()
                .is_some_and(|pid| pid != old)
                && !view.lsp_restart_running
                && !view.lsp_tsdk_restart_pending
        });
        assert_eq!(fixture.pids().len(), 2);
    });
}

#[gpui::test]
fn a_tsdk_change_restarts_the_server_while_a_non_typescript_tab_is_active(cx: &mut TestAppContext) {
    let fixture = Fixture::new(false);
    install_tsdk(&fixture.root, "5.9.3");
    let missing = fixture.temp.path().join("missing");
    let readme = fixture.root.join("README.md");
    fs::write(&readme, "# Readme\n").unwrap();
    with_server(cx, &fixture, |owner, visual| {
        wait(owner, visual, Foundation::language_server_ready);
        let old = owner.read_with(visual, |view, _| view.language_server_process_id().unwrap());
        owner.update(visual, |view, cx| view.open_document(readme, cx));
        visual.run_until_parked();
        owner.update(visual, |view, cx| {
            assert!(!view.typescript_serves_active_document());
            apply_tsdk(view, missing.to_str().unwrap(), cx);
            assert!(view.lsp_restart_running);
            apply_tsdk(view, PROJECT_TSDK, cx);
            assert!(view.lsp_tsdk_restart_pending);
        });
        wait(owner, visual, |view| {
            view.language_server_process_id()
                .is_some_and(|pid| pid != old)
                && !view.lsp_restart_running
                && !view.lsp_tsdk_restart_pending
        });
        assert_eq!(fixture.pids().len(), 2);
    });
}

#[gpui::test]
fn a_missing_relative_tsdk_keeps_the_server_running_with_a_warning(cx: &mut TestAppContext) {
    let fixture = Fixture::new(false);
    with_server(cx, &fixture, |owner, visual| {
        wait(owner, visual, Foundation::language_server_ready);
        owner.update(visual, |view, cx| apply_tsdk(view, PROJECT_TSDK, cx));
        wait(owner, visual, |view| {
            view.language_server_ready()
                && !view.lsp_restart_running
                && view.typescript_status_tooltip().is_some_and(|tooltip| {
                    tooltip.contains("has no tsserver.js") && tooltip.contains("Using Automatic")
                })
        });
    });
}

#[gpui::test]
fn an_unparsable_settings_file_is_left_byte_identical(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, b"");
    let settings = temp.path().join("settings.json");
    let bad = b"// broken\r\n{ \"typescript.tsdk\": }";
    fs::write(&settings, bad).unwrap();
    owner.update(&mut visual, |view, cx| {
        view.config_directory = Some(temp.path().to_owned());
        view.choose_typescript_version(PROJECT_TSDK, cx);
        assert_eq!(
            view.dialog.as_ref().unwrap().title,
            "Fix settings.json first"
        );
    });
    assert_eq!(fs::read(settings).unwrap(), bad);
}

#[gpui::test]
fn the_typescript_picker_reloads_a_clean_settings_tab_and_refuses_a_dirty_one(
    cx: &mut TestAppContext,
) {
    let (temp, owner, mut visual) = setup(cx, b"");
    let settings = temp.path().join("settings.json");
    fs::write(&settings, "{\n  \"theme\": \"dark\",\n}\n").unwrap();
    owner.update(&mut visual, |view, cx| {
        view.config_directory = Some(temp.path().to_owned());
        view.open_document(settings.clone(), cx);
    });
    wait(&owner, &mut visual, |view| {
        view.documents
            .active()
            .is_some_and(|doc| doc.path.ends_with("settings.json") && doc.file.is_some())
    });
    owner.update(&mut visual, |view, cx| {
        view.choose_typescript_version(PROJECT_TSDK, cx)
    });
    let on_disk = fs::read_to_string(&settings).unwrap();
    owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        assert!(!doc.dirty);
        assert_eq!(doc.buffer.as_ref().unwrap().serialize(), on_disk);
    });
    visual.simulate_keystrokes("end");
    visual.simulate_input(" ");
    owner.update(&mut visual, |view, cx| {
        assert!(view.documents.active().unwrap().dirty);
        view.choose_typescript_version("", cx);
        assert_eq!(
            view.dialog.as_ref().unwrap().title,
            "Save settings.json first"
        );
        assert!(view.documents.active().unwrap().dirty);
    });
    assert_eq!(fs::read_to_string(settings).unwrap(), on_disk);
}

#[gpui::test]
fn the_server_widget_shows_the_typescript_version(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, b"");
    owner.update(&mut visual, |view, cx| {
        let mut trust =
            crate::state::trust::FolderTrust::load(temp.path().into(), temp.path().join("trust"));
        trust.dont_trust();
        view.folder_trust = Some(trust);
        view.lsp_status.state = Some(State::Ready {
            encoding: fogbow_lsp::lifecycle::Encoding::Utf16,
            generation: 1,
        });
        view.lsp_status.server = Some(ServerId(1));
        view.receive_language_event(
            view.lsp_epoch,
            crate::state::lsp::Event::TypeScriptVersion {
                server: ServerId(1),
                version: "5.9.3".into(),
                source: "user-setting".into(),
            },
            cx,
        );
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("status-typescript-version").is_some());
    owner.read_with(&visual, |view, _| {
        assert_eq!(
            view.tooltips
                .content_for("language-server-status")
                .unwrap()
                .lines(),
            ["TypeScript source: user-setting"]
        );
    });
}

#[test]
fn an_invalid_tsdk_shows_in_the_status_text() {
    let mut status = crate::state::lsp::Status::default();
    let reason = "typescript.tsdk has no tsserver.js: /project/missing/tsserver.js";
    status.state = Some(State::NotFound(reason.into()));
    assert_eq!(status.presentation(Some(true)).1, reason);
}

#[gpui::test]
fn the_picker_preserves_settings_changed_after_reading_and_reloads_them(cx: &mut TestAppContext) {
    const BEFORE: &str = "{\n  \"editor.fontSize\": 14,\n}\n";
    const EXTERNAL: &str = "{\n  // External editor\n  \"editor.fontSize\": 19,\n}\n";
    let (temp, owner, mut visual) = setup(cx, b"");
    let settings = temp.path().join("settings.json");
    fs::write(&settings, BEFORE).unwrap();
    owner.update(&mut visual, |view, cx| {
        view.config_directory = Some(temp.path().to_owned());
        view.open_document(settings.clone(), cx);
    });
    visual.run_until_parked();
    owner.update(&mut visual, |view, cx| {
        assert_eq!(
            view.documents
                .active()
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .serialize(),
            BEFORE
        );
        view.test_before_settings_publish = Some(|path| fs::write(path, EXTERNAL).unwrap());
        view.choose_typescript_version(PROJECT_TSDK, cx);
    });
    assert_eq!(fs::read_to_string(&settings).unwrap(), EXTERNAL);
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.settings, read_settings(temp.path()).unwrap());
        let doc = view.documents.active().unwrap();
        assert!(!doc.dirty);
        assert_eq!(doc.buffer.as_ref().unwrap().serialize(), EXTERNAL);
        assert_eq!(
            view.dialog.as_ref().unwrap().title,
            "settings.json changed on disk"
        );
    });
}
