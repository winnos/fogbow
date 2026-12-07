use gpui::{
    App, AsyncWindowContext, Window,
    profiler::{self, FrameEvent, FrameTimingCollector},
};
use std::{
    fs, io,
    path::PathBuf,
    process::Command,
    sync::mpsc,
    time::{Duration, Instant},
};
use tempest_ui::{
    foundation::Foundation,
    state::{
        agent_chat_scenes::AgentChatScene,
        scenes::{ChromeScene, Scene},
    },
};
use tempest_ui::{
    measurement,
    state::scenes::{FoldScene, Step},
};

pub fn start(
    window: &mut Window,
    view: gpui::Entity<tempest_ui::foundation::Foundation>,
    scene: &'static tempest_ui::state::scenes::Scene,
    trust_directory: std::path::PathBuf,
    cx: &mut App,
) {
    let insight_scene = insight_kind(scene);
    if insight_scene.is_none() {
        view.update(cx, |view, _| view.disable_inlay_hints_for_driver());
    }
    view.update(cx, |view, cx| {
        view.set_editor_aids_enabled(view_kind(scene).is_some(), cx);
    });
    let analysis_scene = analysis_kind(scene);
    view.update(cx, |view, cx| {
        view.prepare_analysis_scene_driver(analysis_scene, cx)
    });
    let refactor_gen_scene = refactor_gen_kind(scene);
    view.update(cx, |view, cx| {
        view.prepare_refactor_gen_scene_driver(refactor_gen_scene, cx)
    });
    let web_scene = web_kind(scene);
    if web_scene.is_some() && !scene.name.ends_with("-live") {
        view.update(cx, |view, _| view.prepare_web_scene_driver());
    }
    let nav_workbench_scene = nav_workbench_kind(scene);
    if !nav_workbench_code_vision(nav_workbench_scene) {
        view.update(cx, |view, _| view.disable_code_vision_for_driver());
    }
    let frameworks_scene = frameworks_kind(scene);
    if frameworks_scene.is_some()
        && !matches!(scene.name, "fw-svelte-server-live" | "fw-watchers-live")
    {
        view.update(cx, |view, _| view.prepare_frameworks_scene_driver());
    }
    let status_items_scene = status_items_kind(scene);
    let rust_scene = rust_kind(scene);
    let agent_chat_scene = agent_chat_kind(scene);
    if let Some(kind) = agent_chat_scene {
        // RuntimeTrust owns this support directory for the lifetime of the app.
        let root = PathBuf::from(std::env::args_os().nth(1).expect("Agent Chat fixture root"));
        let bin =
            crate::agent_fixture::stage(&trust_directory, &root, kind).unwrap_or_else(|error| {
                eprintln!("tempest-scene-failed: Agent Chat fixture: {error}");
                std::process::exit(1);
            });
        view.update(cx, |view, cx| {
            view.prepare_agent_chat_scene_driver(kind, &bin, cx)
        });
    }
    if rust_scene.is_some() && !scene.name.ends_with("-live") {
        let run_path = std::env::var_os("PATH").unwrap_or_default();
        view.update(cx, |view, _| view.prepare_rust_scene_driver(run_path));
    }
    if scene.name == "rust-server-live" {
        let run_path = std::env::var_os("PATH").unwrap_or_default();
        view.update(cx, |view, _| view.prepare_rust_server_live_scene(run_path));
    }
    let scopes_scene = scopes_kind(scene);
    if scopes_scene.is_some() {
        view.update(cx, |view, _| view.prepare_scopes_scene_driver());
    }
    let python_scene = python_kind(scene);
    if python_scene
        .is_some_and(|kind| kind != tempest_ui::state::python_scenes::PythonScene::DebugLive)
    {
        view.update(cx, |view, _| view.prepare_python_scene_driver());
    }
    profiler::set_trace_enabled(true);
    let collector = FrameTimingCollector::new();
    let window_id = window.window_handle().window_id();
    let scale = window.scale_factor();
    let executor = cx.background_executor().clone();
    window.spawn(cx, async move |cx: &mut AsyncWindowContext| {
        let started = Instant::now();
        let mut collector = collector;
        let mut submitted = None;
        let mut steps_arranged = false;
        let mut diagnostic_hover_arranged = false;
        let mut definition_arranged = false;
        let mut overlays_arranged = false;
        let mut language_document_opened = false;
        let mut language_arranged = false;
        let completion_scene = scene.steps.contains(&tempest_ui::state::scenes::Step::Completion);
        let mut completion_document_opened = false;
        let mut completion_arranged = false;
        let mut completion_ready_frame = None;
        let mut about_visible_at = None;
        let workbench_step = workbench_step(scene);
        let mut workbench_ready_frame = None;
        let fold_scene = scene.steps.iter().find_map(|step| match step {
            Step::Fold(kind) => Some(*kind),
            _ => None,
        });
        if fold_scene.is_some() && !measurement::enabled() {
            eprintln!("tempest-scene-failed: fold scenes require TEMPEST_MEASURE=1 for the submitted frame stamp");
            std::process::exit(1);
        }
        let fold_fixture = fold_scene.map(fold_fixture);
        let mut fold_arranged_at = None;
        let git_scene = scene.steps.iter().find_map(|step| match step {
            Step::Git(kind) => Some(*kind),
            _ => None,
        });
        let refactor_scene = scene.steps.iter().find_map(|step| match step {
            Step::Refactor(kind) => Some(*kind),
            _ => None,
        });
        let git_view_scene = matches!(git_scene, Some(
            tempest_ui::state::scenes::GitScene::DiffSideBySide
                | tempest_ui::state::scenes::GitScene::DiffUnified
                | tempest_ui::state::scenes::GitScene::MergeView
                | tempest_ui::state::scenes::GitScene::MergeResolved
                | tempest_ui::state::scenes::GitScene::BranchesPopup
                | tempest_ui::state::scenes::GitScene::BranchActions
                | tempest_ui::state::scenes::GitScene::BranchNew
                | tempest_ui::state::scenes::GitScene::WidgetOff
                | tempest_ui::state::scenes::GitScene::SyncProgress
                | tempest_ui::state::scenes::GitScene::SyncError
                | tempest_ui::state::scenes::GitScene::CloneDialog
                | tempest_ui::state::scenes::GitScene::CloneProgress
                | tempest_ui::state::scenes::GitScene::CloneInvalid
                | tempest_ui::state::scenes::GitScene::CommitWindow
                | tempest_ui::state::scenes::GitScene::CommitComposing
                | tempest_ui::state::scenes::GitScene::CommitAmend
                | tempest_ui::state::scenes::GitScene::Log
                | tempest_ui::state::scenes::GitScene::RevisionDiff
                | tempest_ui::state::scenes::GitScene::LogFiltered
                | tempest_ui::state::scenes::GitScene::LogFilterTelex
                | tempest_ui::state::scenes::GitScene::LogEmpty
                | tempest_ui::state::scenes::GitScene::HistoryFile
                | tempest_ui::state::scenes::GitScene::HistorySelection
                | tempest_ui::state::scenes::GitScene::TreeMenuGit
                | tempest_ui::state::scenes::GitScene::StashList
                | tempest_ui::state::scenes::GitScene::StashDialog
                | tempest_ui::state::scenes::GitScene::StashDropConfirm
                | tempest_ui::state::scenes::GitScene::VersionControlSettings
                | tempest_ui::state::scenes::GitScene::VcsOperations
                | tempest_ui::state::scenes::GitScene::VcsOperationsFiltered
        ));
        let git_fixture = if let Some(kind) = git_scene {
            let directory = trust_directory.clone();
            Some(executor.spawn(async move { crate::git_fixture::build(kind, &directory) }).await.unwrap_or_else(|error| {
                eprintln!("tempest-scene-failed: Git fixture: {error}");
                std::process::exit(1);
            }))
        } else {
            None
        };
        let mut git_arranged = false;
        let mut git_ready_frame = None;
        let search_scene = scene.steps.iter().find_map(|step| match step {
            Step::Search(kind) => Some(*kind),
            _ => None,
        });
        let search_fixture = search_scene.map(|kind| {
            crate::search_fixture::build(&trust_directory, kind).unwrap_or_else(|error| {
                eprintln!("tempest-scene-failed: search fixture: {error}");
                std::process::exit(1);
            })
        });
        let mut search_arranged = false;
        let mut search_ready_frame = None;
        let debug_scene = scene.steps.iter().find_map(|step| match step {
            Step::Debug(kind) => Some(*kind),
            _ => None,
        });
        let debug_fixture = if let Some(kind) = debug_scene {
            Some(executor.spawn(async move { crate::debug_fixture::build(kind) }).await.unwrap_or_else(|error| {
                eprintln!("tempest-scene-failed: debug fixture: {error}");
                std::process::exit(1);
            }))
        } else {
            None
        };
        let mut debug_ready_frame = None;
        let test_scene = scene.steps.iter().find_map(|step| match step {
            Step::Tests(kind) => Some(*kind),
            _ => None,
        });
        let test_fixture = if test_scene.is_some() {
            Some(executor.spawn(async { test_gutter_fixture() }).await.unwrap_or_else(|error| {
                eprintln!("tempest-scene-failed: test fixture: {error}");
                std::process::exit(1)
            }))
        } else {
            None
        };
        let mut test_ready_frame = None;
        let test_debug_scene = test_debug_kind(scene);
        let mut test_debug_fixture = if let Some(kind) = test_debug_scene {
            executor.spawn(async move { crate::test_debug_fixture::build(kind) })
                .await.unwrap_or_else(|error| {
                    eprintln!("tempest-scene-failed: test and debug fixture: {error}");
                    std::process::exit(1);
                })
        } else {
            None
        };
        let mut test_debug_ready_frame = None;
        let chrome = chrome_kind(scene);
        let mut chrome_ready_frame = None;
        if test_scene == Some(tempest_ui::state::scenes::TestScene::SubjectChooser)
            && let Some((_, root)) = &test_fixture
        {
            let root = root.clone();
            if let Err(error) = executor.spawn(async move { test_subject_fixture(&root) }).await {
                eprintln!("tempest-scene-failed: test subject fixture: {error}");
                std::process::exit(1);
            }
        }
        if test_scene == Some(tempest_ui::state::scenes::TestScene::GutterMenuDebug)
            && let Some((_, root)) = &test_fixture
        {
            let root = root.clone();
            if let Err(error) = executor.spawn(async move {
                tempest_ui::test_scenes::prepare_test_debug_menu_fixture(&root)
            }).await {
                eprintln!("tempest-scene-failed: test debug menu fixture: {error}");
                std::process::exit(1);
            }
        }
        let mut refactor_arranged = false;
        let mut refactor_ready_frame = None;
        let quality_scene = scene.steps.iter().find_map(|step| match step {
            Step::Quality(kind) => Some(*kind),
            _ => None,
        });
        let live_worker_root = (quality_scene == Some(tempest_ui::state::quality_scenes::QualityScene::WorkerLive)).then(|| {
            let root = std::path::PathBuf::from(std::env::args_os().nth(1).expect("ESLint scene fixture root"));
            if !root.join("node_modules/.bin/eslint").is_file() || !root.join("eslint.config.mjs").is_file() || !root.join("flat.js").is_file() {
                eprintln!("tempest-scene-failed: run fixtures/ts-sample/prepare.sh and pass fixtures/eslint-flat as the project root");
                std::process::exit(1);
            }
            root
        });
        let quality_fixture = if let Some(kind) = quality_scene && live_worker_root.is_none() {
            Some(executor.spawn(async move { quality_fixture(kind) }).await.unwrap_or_else(|error| {
                eprintln!("tempest-scene-failed: code quality fixture: {error}");
                std::process::exit(1);
            }))
        } else {
            None
        };
        let mut quality_ready_frame = None;
        let prettier_live = scene.steps.contains(&Step::PrettierLive);
        let breakpoint_scene = breakpoint_kind(scene);
        let breakpoint_fixture = if let Some(kind) = breakpoint_scene {
            Some(executor.spawn(async move { crate::breakpoint_fixture::build(kind) }).await.unwrap_or_else(|error| {
                eprintln!("tempest-scene-failed: breakpoint fixture: {error}");
                std::process::exit(1);
            }))
        } else {
            None
        };
        let mut breakpoint_ready_frame = None;
        let json_scene = json_kind(scene);
        let json_fixture = if let Some(kind) = json_scene {
            Some(executor.spawn(async move { crate::json_fixture::build(kind) }).await.unwrap_or_else(|error| {
                eprintln!("tempest-scene-failed: JSON fixture: {error}");
                std::process::exit(1);
            }))
        } else {
            None
        };
        let mut json_ready_frame = None;
        let nav_scene = nav_kind(scene);
        let nav_root = nav_scene.map(|_| {
            PathBuf::from(std::env::args_os().nth(1).expect("navigation scene fixture root"))
                .canonicalize()
                .expect("existing navigation scene fixture root")
        });
        let mut nav_ready_frame = None;
        let mut insight_ready_frame = None;
        let view_scene = view_kind(scene);
        let view_root = view_scene.map(|_| {
            PathBuf::from(std::env::args_os().nth(1).expect("editor view scene fixture root"))
                .canonicalize()
                .expect("existing editor view scene fixture root")
        });
        let mut view_ready_frame = None;
        let history_run_scene = history_run_kind(scene);
        let mut history_run_ready_frame = None;
        let history_run_root = if let Some(kind) = history_run_scene {
            let root = PathBuf::from(std::env::args_os().nth(1).expect("scene fixture root"));
            let support = trust_directory.clone();
            Some(executor.spawn(async move {
                let root = root.canonicalize()?;
                tempest_ui::history_run_scenes::prepare_history_run_scene(kind, &root, &support)?;
                Ok::<_, Box<dyn std::error::Error + Send + Sync>>(root)
            }).await.unwrap_or_else(|error| {
                eprintln!("tempest-scene-failed: History or Run fixture: {error}");
                std::process::exit(1);
            }))
        } else {
            None
        };
        // Install scenes rewrite package metadata, so they prepare a copy the driver owns.
        let mut install_fixture = if install_notice_scene(history_run_scene) && let Some(source) = history_run_root.clone() {
            Some(executor.spawn(async move { install_scene_fixture(&source) }).await.unwrap_or_else(|error| {
                eprintln!("tempest-scene-failed: install fixture: {error}");
                std::process::exit(1);
            }))
        } else {
            None
        };
        let history_run_root = install_fixture.as_ref().map(|(_, root)| root.clone()).or(history_run_root);
        // Run and tsconfig-chooser scenes add files, so they also prepare a copy the driver owns.
        let mut run_fixture = if let Some(kind) = history_run_scene.filter(|kind| tempest_ui::history_run_scenes::run_scene_adds_files(*kind))
            && let Some(source) = history_run_root.clone() {
            Some(executor.spawn(async move { run_scene_fixture(kind, &source) }).await.unwrap_or_else(|error| {
                eprintln!("tempest-scene-failed: run fixture: {error}");
                std::process::exit(1);
            }))
        } else {
            None
        };
        let history_run_root = run_fixture.as_ref().map(|(_, root)| root.clone()).or(history_run_root);
        let assist_scene = assist_kind(scene);
        let assist_root = assist_scene.map(|_| {
            PathBuf::from(std::env::args_os().nth(1).expect("edit assist scene fixture root"))
                .canonicalize()
                .expect("existing edit assist scene fixture root")
        });
        let mut assist_ready_frame = None;
        let mut analysis_ready_frame = None;
        let mut refactor_gen_ready_frame = None;
        let mut web_ready_frame = None;
        let mut nav_workbench_ready_frame = None;
        let mut frameworks_ready_frame = None;
        let mut rust_ready_frame = None;
        let mut agent_chat_ready_frame = None;
        let mut scopes_ready_frame = None;
        let mut status_items_ready_frame = None;
        let mut python_ready_frame = None;
        let mut window_number = None;
        let (tx, rx) = mpsc::channel();
        executor.spawn(async move {
            let result = Command::new("/usr/bin/swift").arg("-e")
                .arg(include_str!("../../../scripts/window-id.swift"))
                .arg(std::process::id().to_string()).output()
                .map_err(|error| error.to_string()).and_then(|output| {
                    if !output.status.success() { return Err(format!("{}: {}", output.status, String::from_utf8_lossy(&output.stderr))); }
                    String::from_utf8_lossy(&output.stdout).trim().parse::<u32>().map_err(|error| error.to_string())
                });
            let _ = tx.send(result);
        }).detach();
        loop {
            executor.timer(Duration::from_millis(10)).await;
            for event in collector.collect_unseen() {
                if let FrameEvent::Present(frame) = event
                    && frame.window_id == window_id {
                    submitted = Some(frame.present_end);
                }
            }
            if window_number.is_none() {
                match rx.try_recv() {
                    Ok(Ok(id)) => window_number = Some(id),
                    Ok(Err(error)) => { eprintln!("tempest-scene-failed: window id: {error}"); std::process::exit(1); }
                    Err(mpsc::TryRecvError::Disconnected) => { eprintln!("tempest-scene-failed: window-id worker ended"); std::process::exit(1); }
                    Err(mpsc::TryRecvError::Empty) => {}
                }
            }
            let foreground = cx.update(|window, cx| {
                if window.is_window_active() { return true; }
                cx.activate(true);
                window.activate_window();
                false
            }).unwrap_or(false);
            if !foreground {
                if completion_arranged {
                    eprintln!("tempest-scene-restart: completion window lost foreground");
                    completion_arranged = false;
                    completion_ready_frame = None;
                }
                language_arranged = false;
                diagnostic_hover_arranged = false;
            }
            if !steps_arranged && foreground {
                steps_arranged = cx.update(|window, cx| view.update(cx, |view, cx| {
                    if chrome.is_some() {
                        return true;
                    }
                    if workbench_step.is_some_and(workbench_trusted) && view.trust_dialog_visible() {
                        view.answer_folder_trust(true, cx);
                    }
                    if matches!(fold_scene, Some(FoldScene::ChevronsHover | FoldScene::Diagnostic))
                        && view.trust_dialog_visible()
                    {
                        view.answer_folder_trust(true, cx);
                    }
                    if prettier_live && view.trust_dialog_visible() {
                        view.answer_folder_trust(true, cx);
                        return false;
                    }
                    if insight_scene.is_some() && view.trust_dialog_visible() {
                        view.answer_folder_trust(true, cx);
                        return false;
                    }
                    if install_notice_scene(history_run_scene) && view.trust_dialog_visible() {
                        view.answer_folder_trust(true, cx);
                    }
                    if let Some(kind) = analysis_scene
                        && view.trust_dialog_visible() {
                        let trusted = kind != tempest_ui::state::scenes::AnalysisScene::CodeStyleUnread;
                        view.answer_folder_trust(trusted, cx);
                        return false;
                    }
                    if web_scene.is_some() && view.trust_dialog_visible() {
                        view.answer_folder_trust(scene.name.ends_with("-live"), cx);
                        return false;
                    }
                    if nav_workbench_trusted(nav_workbench_scene) && view.trust_dialog_visible() {
                        view.answer_folder_trust(true, cx);
                        return false;
                    }
                    if matches!(scene.name, "fw-svelte-server-live" | "fw-watchers-live")
                        && view.trust_dialog_visible()
                    {
                        view.answer_folder_trust(true, cx);
                        return false;
                    }
                    if frameworks_scene.is_some() && view.trust_dialog_visible() {
                        if frameworks_scene.is_some_and(|kind| kind.requires_watcher_trust() || kind.alias_scene()) {
                            view.answer_folder_trust(true, cx);
                            return false;
                        }
                        view.answer_folder_trust(false, cx);
                        return false;
                    }
                    if rust_scene.is_some() && view.trust_dialog_visible() {
                        view.answer_folder_trust(true, cx);
                        return false;
                    }
                    if let Some(kind) = agent_chat_scene
                        && view.trust_dialog_visible() {
                        view.answer_folder_trust(kind.requires_folder_trust(), cx);
                        return false;
                    }
                    if scopes_scene.is_some() && view.trust_dialog_visible() {
                        view.answer_folder_trust(false, cx);
                        return false;
                    }
                    if status_items_scene.is_some() && view.trust_dialog_visible() {
                        view.answer_folder_trust(true, cx);
                        return false;
                    }
                    if python_scene.is_some_and(|kind| kind.requires_folder_trust()) && view.trust_dialog_visible() {
                        view.answer_folder_trust(true, cx);
                        return false;
                    }
                    if python_scene.is_some() && view.trust_dialog_visible() {
                        view.answer_folder_trust(false, cx);
                        return false;
                    }
                    if scene.name != "dialog-trust" && view.trust_dialog_visible() {
                        view.answer_folder_trust(features_main(scene) || nav_scene.is_some() || live_worker_root.is_some(), cx);
                    }
                    if scene.name == "dialog-trust" && !view.trust_dialog_visible() || scene.name != "dialog-trust" && view.server_trust().is_none() {
                        return false;
                    }
                    if let Some((_, root)) = &install_fixture
                        && !view.open_install_notice_scene_root(root, &trust_directory, window, cx) {
                        return false;
                    }
                    if let Some((_, root)) = &run_fixture
                        && !view.open_install_notice_scene_root(root, &trust_directory, window, cx) {
                        return false;
                    }
                    arrange(scene, false, view, window, cx);
                    if let Some((_, path)) = &fold_fixture {
                        view.open_document(path.clone(), cx);
                    }
                    true
                })).unwrap_or(false);
            }
            if foreground && features_main(scene) && steps_arranged && !definition_arranged {
                definition_arranged = cx.update(|window,cx|view.update(cx,|view,cx|view.arrange_main_definition(window,cx))).unwrap_or(false);
            }
            if foreground && features_main(scene) && definition_arranged && !overlays_arranged {
                overlays_arranged = cx.update(|window,cx|view.update(cx,|view,cx| {arrange(scene,true,view,window,cx);(scene.name != "menu-context-editor" || view.editor_menu_visible()) && (scene.name != "menu-context-tab" || view.tab_menu_visible()) && (!features_picker(scene) || view.picker_ready())})).unwrap_or(false);
            }
            if let Some(step) = language_step(scene)
                && foreground && overlays_arranged && !language_arranged {
                language_arranged = cx.update(|window, cx| view.update(cx, |view, cx| {
                    if matches!(step, tempest_ui::state::scenes::Step::HoverDoc | tempest_ui::state::scenes::Step::Signature | tempest_ui::state::scenes::Step::Deprecated | tempest_ui::state::scenes::Step::Targets) {
                        if !language_document_opened {
                            let root = std::path::PathBuf::from(std::env::args_os().nth(1).expect("scene fixture root"));
                            view.open_document(root.join("src/session/backends.ts"), cx);
                            language_document_opened = true;
                            return false;
                        }
                        if !view.documents_ready() || !view.active_syntax_ready() || !view.language_server_settled() {
                            return false;
                        }
                    }
                    arrange_language_scene(step, view, window, cx)
                })).unwrap_or(false);
            }
            if foreground && completion_scene && overlays_arranged && !completion_arranged {
                completion_arranged = cx.update(|window, cx| view.update(cx, |view, cx| {
                    if !completion_document_opened {
                        let relative = match scene.name {
                            "completion-doc" | "completion-doc-narrow" | "completion-flip"
                            | "completion-with-signature" | "completion-deprecated" => "src/session/backends.ts",
                            "snippet-session" => "src/completion/format.ts",
                            "completion-tsx" => "src/completion/view.tsx",
                            _ => "src/completion/uses-format.ts",
                        };
                        let root = std::path::PathBuf::from(std::env::args_os().nth(1).expect("scene fixture root"));
                        view.open_document(root.join(relative), cx);
                        completion_document_opened = true;
                        return false;
                    }
                    if !view.documents_ready() || !view.active_syntax_ready() || !view.language_server_settled() {
                        return false;
                    }
                    view.arrange_completion_scene(scene.name, window, cx)
                })).unwrap_or(false);
            }
            if foreground && scene.name == "main" && definition_arranged {
                diagnostic_hover_arranged = cx.update(|_,cx|view.update(cx,|view,cx| {
                    if !view.diagnostic_hover_visible() { view.arrange_diagnostic_hover(cx); }
                    view.diagnostic_hover_visible()
                })).unwrap_or(false);
            }
            // The callback on_next_frame runs before drawing. Read the submission
            // journal instead, then wait for the scene's initial redraws to settle.
            let find_ready = find_step(scene).is_none_or(|step| overlays_arranged && cx.update(|window, cx| view.update(cx, |view, cx| view.arrange_find_ready(step, window, cx))).unwrap_or(false));
            let completion_ready = !completion_scene || completion_arranged && cx.update(|window, cx| view.update(cx, |view, cx| view.arrange_completion_scene_ready(scene.name, window, cx))).unwrap_or(false);
            if completion_scene {
                if !completion_ready {
                    completion_ready_frame = None;
                } else if completion_ready_frame.is_none() {
                    completion_ready_frame = Some(Instant::now());
                    let _ = cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
                }
            }
            let language_ready = language_step(scene).is_none_or(|step| language_arranged && cx.update(|_, cx| language_scene_ready(step, view.read(cx))).unwrap_or(false));
            let workbench_ready = workbench_step.is_none_or(|step| {
                let ready = foreground && steps_arranged && cx.update(|window, cx| view.update(cx, |view, cx| {
                    (!scene.tree_required || view.tree_scene_ready(cx)) && view.arrange_workbench_scene(step, window, cx)
                })).unwrap_or(false);
                if !ready {
                    workbench_ready_frame = None;
                    return false;
                }
                let ready_at = *workbench_ready_frame.get_or_insert_with(|| {
                    let now = Instant::now();
                    let _ = cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
                    now
                });
                submitted.is_some_and(|painted| painted >= ready_at)
            });
            if let Some(kind) = fold_scene
                && foreground && steps_arranged && fold_arranged_at.is_none() {
                fold_arranged_at = cx.update(|window, cx| {
                    let arranged = view.update(cx, |view, cx| view.arrange_fold_scene(kind, window, cx));
                    if !arranged {
                        return None;
                    }
                    if let Some(position) = view.read(cx).arrange_fold_hover_point(kind, window, cx) {
                        window.dispatch_event(
                            gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                                position,
                                ..Default::default()
                            }),
                            cx,
                        );
                    }
                    let after = measurement::now();
                    view.update(cx, |_, cx| cx.notify());
                    Some(after)
                }).ok().flatten();
            }
            let fold_frame = fold_scene.zip(fold_arranged_at).and_then(|(kind, after)| {
                cx.update(|_, cx| {
                    measurement::collect(cx);
                    let revision = view.read(cx).arrange_fold_scene_revision(kind)?;
                    measurement::record(|m| m.fold_viewport_submitted(revision, after))
                        .unwrap_or(false)
                        .then_some(revision)
                }).ok().flatten()
            });
            let git_ready = git_scene.zip(git_fixture.as_ref()).is_none_or(|(kind, fixture)| {
                if !foreground || !steps_arranged {
                    return false;
                }
                let ready = cx.update(|window, cx| view.update(cx, |view, cx| {
                    if !git_arranged {
                        view.arrange_git_scene(kind, fixture, &trust_directory, window, cx);
                        git_arranged = true;
                        return false;
                    }
                    if view.trust_dialog_visible() {
                        view.answer_folder_trust(true, cx);
                    }
                    view.advance_git_scene(kind, fixture, window, cx);
                    view.git_scene_ready(kind)
                })).unwrap_or(false);
                if !ready {
                    git_ready_frame = None;
                    return false;
                }
                let ready_at = *git_ready_frame.get_or_insert_with(|| {
                    let now = Instant::now();
                    let _ = cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
                    now
                });
                submitted.is_some_and(|painted| painted >= ready_at)
            });
            let search_ready = search_scene.zip(search_fixture.as_ref()).is_none_or(|(kind, fixture)| {
                if !foreground || !steps_arranged {
                    return false;
                }
                let ready = cx.update(|window, cx| view.update(cx, |view, cx| {
                    if !search_arranged {
                        view.arrange_search_scene(kind, fixture, &trust_directory, window, cx);
                        search_arranged = true;
                    }
                    if view.trust_dialog_visible() {
                        view.answer_folder_trust(true, cx);
                    }
                    view.advance_search_scene(kind, window, cx);
                    view.search_scene_ready(kind)
                })).unwrap_or(false);
                if !ready {
                    search_ready_frame = None;
                    return false;
                }
                let ready_at = *search_ready_frame.get_or_insert_with(|| {
                    let now = Instant::now();
                    let _ = cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
                    now
                });
                submitted.is_some_and(|painted| painted >= ready_at)
            });
            let debug_ready = debug_scene.zip(debug_fixture.as_ref()).is_none_or(|(kind, (_, root))| {
                if !foreground || !steps_arranged {
                    return false;
                }
                let ready = cx.update(|window, cx| view.update(cx, |view, cx| {
                    if !view.debug_scene_ready(kind) {
                        view.arrange_debug_scene(kind, root, window, cx);
                    }
                    view.debug_scene_ready(kind)
                })).unwrap_or(false);
                if !ready {
                    debug_ready_frame = None;
                    return false;
                }
                let ready_at = *debug_ready_frame.get_or_insert_with(|| {
                    let now = Instant::now();
                    let _ = cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
                    now
                });
                submitted.is_some_and(|painted| painted >= ready_at)
            });
            let refactor_ready = refactor_scene.is_none_or(|kind| {
                if !foreground || !steps_arranged {
                    return false;
                }
                let ready = cx.update(|window, cx| view.update(cx, |view, cx| {
                    if !refactor_arranged {
                        view.arrange_refactor_scene(kind, window, cx);
                        refactor_arranged = true;
                    }
                    view.refactor_scene_ready(kind)
                })).unwrap_or(false);
                if !ready {
                    refactor_ready_frame = None;
                    return false;
                }
                let ready_at = *refactor_ready_frame.get_or_insert_with(|| {
                    let now = Instant::now();
                    let _ = cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
                    now
                });
                submitted.is_some_and(|painted| painted >= ready_at)
            });
            let agent_diff = agent_chat_scene == Some(AgentChatScene::DiffTab);
            let arranged = foreground && steps_arranged && find_ready && language_ready && completion_ready && (!completion_scene || completion_ready_frame.zip(submitted).is_some_and(|(ready, painted)| painted >= ready)) && cx.update(|_, cx| view.read(cx).documents_ready() && caret_scene_ready(scene, view.read(cx)) && (!features_main(scene) || (definition_arranged && overlays_arranged && view.read(cx).language_server_settled() && (language_step(scene).is_some() || completion_scene || view.read(cx).active_diagnostic_codes() == ["6133", "2322"]))) && (!features_picker(scene) || view.read(cx).picker_ready()) && (scene.name != "main" || view.read(cx).diagnostic_hover_visible()) && (scene.name != "menu-context-editor" || view.read(cx).editor_menu_visible()) && (scene.name != "menu-context-tab" || view.read(cx).tab_menu_visible()) && (scene.name != "dialog-conflict" || view.read(cx).save_conflict_visible()) && (scene.name != "dialog-quit" || view.read(cx).quit_dialog_visible()) && (scene.name != "status-not-found" || view.read(cx).language_server_not_found()) && (scene.name != "settings-error" || view.read(cx).arrange_settings_error_ready()) && (git_view_scene || agent_diff || history_run_scene.is_some() || view.read(cx).active_syntax_ready()) && (!scene.tooltip_required || view.read(cx).tooltip_visible()) && (!scene.tree_required || view.read(cx).tree_scene_ready(cx))).unwrap_or(false) && workbench_ready;
            let arranged = arranged && (fold_scene.is_none() || fold_frame.is_some());
            let arranged = arranged && git_ready;
            let arranged = arranged && search_ready;
            let arranged = arranged && debug_ready;
            let about_ready = scene.name != "dialog-about" || about_frame_ready(
                cx.update(|_, cx| view.read(cx).about_dialog_visible()).unwrap_or(false),
                &mut about_visible_at,
                submitted,
                || { let _ = cx.update(|_, cx| view.update(cx, |_, cx| cx.notify())); },
            );
            let arranged = arranged && about_ready;
            let test_ready = test_scene.zip(test_fixture.as_ref()).is_none_or(|(kind, (_, root))| {
                if !foreground || !steps_arranged {
                    return false;
                }
                let ready = cx.update(|window, cx| view.update(cx, |view, cx| {
                    if !view.test_scene_ready(kind) {
                        view.arrange_test_scene(kind, root, window, cx);
                    }
                    view.test_scene_ready(kind)
                })).unwrap_or(false);
                if !ready {
                    test_ready_frame = None;
                    return false;
                }
                let ready_at = *test_ready_frame.get_or_insert_with(|| {
                    let now = Instant::now();
                    let _ = cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
                    now
                });
                submitted.is_some_and(|painted| painted >= ready_at)
            });
            let arranged = arranged && test_ready;
            let test_debug_ready = test_debug_scene.is_none_or(|kind| {
                if !foreground || !steps_arranged {
                    return false;
                }
                let ready = cx.update(|window, cx| view.update(cx, |view, cx| {
                    let root = test_debug_fixture.as_ref().map(|(_, root)| root.as_path());
                    advance_test_debug_scene(kind, root, view, window, cx)
                })).unwrap_or(false);
                if !ready {
                    test_debug_ready_frame = None;
                    return false;
                }
                let ready_at = *test_debug_ready_frame.get_or_insert_with(|| {
                    let now = Instant::now();
                    let _ = cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
                    now
                });
                submitted.is_some_and(|painted| painted >= ready_at)
            });
            let arranged = arranged && test_debug_ready;
            let chrome_ready = chrome.is_none_or(|kind| {
                let ready = foreground && cx.update(|window, cx| view.update(cx, |view, cx| {
                    advance_chrome_scene(kind, view, window, cx)
                })).unwrap_or(false);
                if !ready {
                    chrome_ready_frame = None;
                    return false;
                }
                let ready_at = *chrome_ready_frame.get_or_insert_with(|| {
                    let now = Instant::now();
                    let _ = cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
                    now
                });
                submitted.is_some_and(|painted| painted >= ready_at)
            });
            let arranged = arranged && chrome_ready;
            let arranged = arranged && refactor_ready;
            let quality_root = live_worker_root.as_ref().or_else(|| quality_fixture.as_ref().map(|(_, root)| root));
            let quality_ready = quality_scene.zip(quality_root).is_none_or(|(kind, root)| {
                if !foreground || !steps_arranged {
                    return false;
                }
                let ready = cx.update(|window, cx| view.update(cx, |view, cx| {
                    if !view.quality_scene_ready(kind) {
                        view.arrange_quality_scene(kind, root, window, cx);
                    }
                    view.quality_scene_ready(kind)
                })).unwrap_or(false);
                if !ready {
                    quality_ready_frame = None;
                    return false;
                }
                let ready_at = *quality_ready_frame.get_or_insert_with(|| {
                    let now = Instant::now();
                    let _ = cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
                    now
                });
                submitted.is_some_and(|painted| painted >= ready_at)
            });
            let arranged = arranged && quality_ready;
            let arranged = arranged && (!prettier_live || cx.update(|_, cx| {
                let view = view.read(cx);
                view.documents_ready() && view.active_syntax_ready()
            }).unwrap_or(false));
            let breakpoint_ready = breakpoint_scene.zip(breakpoint_fixture.as_ref()).is_none_or(|(kind, (_, root))| {
                if !foreground || !steps_arranged {
                    return false;
                }
                let ready = cx.update(|window, cx| view.update(cx, |view, cx| {
                    if !view.breakpoint_scene_ready(kind) {
                        view.arrange_breakpoint_scene(kind, root, window, cx);
                    }
                    view.breakpoint_scene_ready(kind)
                })).unwrap_or(false);
                if !ready {
                    breakpoint_ready_frame = None;
                    return false;
                }
                let ready_at = *breakpoint_ready_frame.get_or_insert_with(|| {
                    let now = Instant::now();
                    let _ = cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
                    now
                });
                submitted.is_some_and(|painted| painted >= ready_at)
            });
            let arranged = arranged && breakpoint_ready;
            let json_ready = json_scene.zip(json_fixture.as_ref()).is_none_or(|(kind, (_, root))| {
                if !foreground || !steps_arranged {
                    return false;
                }
                let ready = cx.update(|window, cx| view.update(cx, |view, cx| {
                    if !view.json_scene_ready(kind) {
                        view.arrange_json_scene(kind, root, window, cx);
                    }
                    view.json_scene_ready(kind)
                })).unwrap_or(false);
                if !ready {
                    json_ready_frame = None;
                    return false;
                }
                let ready_at = *json_ready_frame.get_or_insert_with(|| {
                    let now = Instant::now();
                    let _ = cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
                    now
                });
                submitted.is_some_and(|painted| painted >= ready_at)
            });
            let arranged = arranged && json_ready;
            let nav_ready = nav_scene.zip(nav_root.as_ref()).is_none_or(|(kind, root)| {
                if !foreground || !steps_arranged {
                    return false;
                }
                let ready = cx.update(|window, cx| view.update(cx, |view, cx| {
                    if !view.tree_scene_ready(cx) {
                        return false;
                    }
                    if !view.nav_scene_ready(kind) {
                        view.arrange_nav_scene(kind, root, window, cx);
                    }
                    view.nav_scene_ready(kind)
                })).unwrap_or(false);
                if !ready {
                    nav_ready_frame = None;
                    return false;
                }
                let ready_at = *nav_ready_frame.get_or_insert_with(|| {
                    let now = Instant::now();
                    let _ = cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
                    now
                });
                submitted.is_some_and(|painted| painted >= ready_at)
            });
            let arranged = arranged && nav_ready;
            let insight_ready = insight_scene.is_none_or(|kind| {
                if !foreground || !steps_arranged {
                    return false;
                }
                let ready = cx.update(|window, cx| view.update(cx, |view, cx| {
                    if !view.tree_scene_ready(cx) {
                        return false;
                    }
                    if !view.insight_scene_ready(kind) {
                        view.arrange_insight_scene(kind, window, cx);
                    }
                    view.insight_scene_ready(kind)
                })).unwrap_or(false);
                if !ready {
                    insight_ready_frame = None;
                    return false;
                }
                let ready_at = *insight_ready_frame.get_or_insert_with(|| {
                    let now = Instant::now();
                    let _ = cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
                    now
                });
                submitted.is_some_and(|painted| painted >= ready_at)
            });
            let arranged = arranged && insight_ready;
            let view_ready = view_scene.zip(view_root.as_ref()).is_none_or(|(kind, root)| {
                let ready = foreground && steps_arranged && cx.update(|window, cx| view.update(cx, |view, cx| {
                    if !view.tree_scene_ready(cx) {
                        return false;
                    }
                    if !view.view_scene_ready(kind) {
                        view.arrange_view_scene(kind, root, window, cx);
                    }
                    view.view_scene_ready(kind)
                })).unwrap_or(false);
                if !ready {
                    view_ready_frame = None;
                    return false;
                }
                let ready_at = *view_ready_frame.get_or_insert_with(|| {
                    let now = Instant::now();
                    let _ = cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
                    now
                });
                submitted.is_some_and(|painted| painted >= ready_at)
            });
            let arranged = arranged && view_ready;
            let history_run_ready = history_run_scene.zip(history_run_root.as_deref()).is_none_or(|(kind, root)| {
                if !foreground || !steps_arranged {
                    return false;
                }
                let ready = cx.update(|window, cx| view.update(cx, |view, cx| {
                    if !view.history_run_scene_ready(kind) {
                        view.arrange_history_run_scene(kind, root, window, cx);
                    }
                    view.history_run_scene_settled(kind, cx)
                })).unwrap_or(false);
                if !ready {
                    history_run_ready_frame = None;
                    return false;
                }
                let ready_at = *history_run_ready_frame.get_or_insert_with(|| {
                    let now = Instant::now();
                    let _ = cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
                    now
                });
                submitted.is_some_and(|painted| painted >= ready_at)
            });
            // An empty History tab has no diff rows, which the generic document check requires.
            // The syntax wait of a History or Run scene is part of history_run_scene_settled.
            let arranged = (arranged
                || history_run_scene == Some(tempest_ui::state::history_run_scenes::HistoryRunScene::Empty))
                && history_run_ready;
            let assist_ready = assist_scene.zip(assist_root.as_ref()).is_none_or(|(kind, root)| {
                let ready = foreground && steps_arranged && cx.update(|window, cx| view.update(cx, |view, cx| {
                    if !view.tree_scene_ready(cx) {
                        return false;
                    }
                    if !view.assist_scene_ready(kind) {
                        view.arrange_assist_scene(kind, root, window, cx);
                    }
                    view.assist_scene_ready(kind)
                })).unwrap_or(false);
                if !ready {
                    assist_ready_frame = None;
                    return false;
                }
                let ready_at = *assist_ready_frame.get_or_insert_with(|| {
                    let now = Instant::now();
                    let _ = cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
                    now
                });
                submitted.is_some_and(|painted| painted >= ready_at)
            });
            let arranged = arranged && assist_ready;
            let analysis_ready = analysis_scene.is_none_or(|kind| {
                if !foreground || !steps_arranged {
                    return false;
                }
                let ready = cx.update(|window, cx| view.update(cx, |view, cx| {
                    advance_analysis_scene(kind, view, window, cx)
                })).unwrap_or(false);
                if !ready {
                    analysis_ready_frame = None;
                    return false;
                }
                let ready_at = *analysis_ready_frame.get_or_insert_with(|| {
                    let now = Instant::now();
                    let _ = cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
                    now
                });
                submitted.is_some_and(|painted| painted >= ready_at)
            });
            let arranged = arranged && analysis_ready;
            let refactor_gen_ready = refactor_gen_scene.is_none_or(|kind| {
                if !foreground || !steps_arranged {
                    return false;
                }
                let ready = cx.update(|window, cx| view.update(cx, |view, cx| {
                    advance_refactor_gen_scene(kind, view, window, cx)
                })).unwrap_or(false);
                if !ready {
                    refactor_gen_ready_frame = None;
                    return false;
                }
                let ready_at = *refactor_gen_ready_frame.get_or_insert_with(|| {
                    let now = Instant::now();
                    let _ = cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
                    now
                });
                submitted.is_some_and(|painted| painted >= ready_at)
            });
            let arranged = arranged && refactor_gen_ready;
            let web_ready = web_scene.is_none_or(|kind| {
                let ready = foreground && steps_arranged && cx.update(|window, cx| {
                    view.update(cx, |view, cx| advance_web_scene(kind, view, window, cx))
                }).unwrap_or(false);
                if !ready {
                    web_ready_frame = None;
                    return false;
                }
                let ready_at = *web_ready_frame.get_or_insert_with(|| {
                    let now = Instant::now();
                    let _ = cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
                    now
                });
                submitted.is_some_and(|painted| painted >= ready_at)
            });
            let nav_workbench_ready = nav_workbench_scene.is_none_or(|kind| {
                if !foreground || !steps_arranged {
                    return false;
                }
                let ready = cx.update(|window, cx| view.update(cx, |view, cx| {
                    advance_nav_workbench_scene(kind, scene.tree_required, view, window, cx)
                })).unwrap_or(false);
                if !ready {
                    nav_workbench_ready_frame = None;
                    return false;
                }
                let ready_at = *nav_workbench_ready_frame.get_or_insert_with(|| {
                    let now = Instant::now();
                    let _ = cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
                    now
                });
                submitted.is_some_and(|painted| painted >= ready_at)
            });
            let arranged = arranged && web_ready && nav_workbench_ready;
            let frameworks_ready = frameworks_scene.is_none_or(|kind| {
                let ready = foreground && steps_arranged && cx.update(|window, cx| {
                    view.update(cx, |view, cx| advance_frameworks_scene(kind, view, window, cx))
                }).unwrap_or(false);
                if !ready {
                    frameworks_ready_frame = None;
                    return false;
                }
                let ready_at = *frameworks_ready_frame.get_or_insert_with(|| {
                    let now = Instant::now();
                    let _ = cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
                    now
                });
                submitted.is_some_and(|painted| painted >= ready_at)
            });
            let rust_ready = rust_scene.is_none_or(|kind| {
                let ready = foreground && steps_arranged && cx.update(|window, cx| {
                    view.update(cx, |view, cx| advance_rust_scene(kind, view, window, cx))
                }).unwrap_or(false);
                if !ready {
                    rust_ready_frame = None;
                    return false;
                }
                let ready_at = *rust_ready_frame.get_or_insert_with(|| {
                    let now = Instant::now();
                    let _ = cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
                    now
                });
                submitted.is_some_and(|painted| painted >= ready_at)
            });
            let arranged = arranged && rust_ready;
            let agent_chat_ready = agent_chat_scene.is_none_or(|kind| {
                let ready = foreground && steps_arranged && cx.update(|window, cx| {
                    view.update(cx, |view, cx| view.advance_agent_chat_scene(kind, window, cx))
                }).unwrap_or(false);
                if !ready {
                    agent_chat_ready_frame = None;
                    return false;
                }
                let ready_at = *agent_chat_ready_frame.get_or_insert_with(|| {
                    let now = Instant::now();
                    let _ = cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
                    now
                });
                submitted.is_some_and(|painted| painted >= ready_at)
            });
            let arranged = arranged && agent_chat_ready;
            let scopes_ready = scopes_scene.is_none_or(|kind| {
                let ready = foreground && steps_arranged && cx.update(|window, cx| {
                    view.update(cx, |view, cx| advance_scopes_scene(kind, view, window, cx))
                }).unwrap_or(false);
                if !ready {
                    scopes_ready_frame = None;
                    return false;
                }
                let ready_at = *scopes_ready_frame.get_or_insert_with(|| {
                    let now = Instant::now();
                    let _ = cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
                    now
                });
                submitted.is_some_and(|painted| painted >= ready_at)
            });
            let status_items_ready = status_items_scene.is_none_or(|kind| {
                let ready = foreground && steps_arranged && cx.update(|window, cx| {
                    view.update(cx, |view, cx| advance_status_items_scene(kind, view, window, cx))
                }).unwrap_or(false);
                if !ready {
                    status_items_ready_frame = None;
                    return false;
                }
                let ready_at = *status_items_ready_frame.get_or_insert_with(|| {
                    let now = Instant::now();
                    let _ = cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
                    now
                });
                submitted.is_some_and(|painted| painted >= ready_at)
            });
            let arranged = arranged && frameworks_ready && scopes_ready && status_items_ready;
            let python_ready = python_scene.is_none_or(|kind| {
                let ready = foreground && steps_arranged && cx.update(|window, cx| {
                    view.update(cx, |view, cx| advance_python_scene(kind, view, window, cx))
                }).unwrap_or(false);
                if !ready {
                    python_ready_frame = None;
                    return false;
                }
                let ready_at = *python_ready_frame.get_or_insert_with(|| {
                    let now = Instant::now();
                    let _ = cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
                    now
                });
                submitted.is_some_and(|painted| painted >= ready_at)
            });
            let arranged = arranged && python_ready;
            // The sync scene keeps presenting frames while its spinner is running.
            let animated_ready = git_ready_frame.filter(|_| {
                git_scene == Some(tempest_ui::state::scenes::GitScene::SyncProgress)
            });
            if let (Some(last), Some(id)) = (submitted, window_number)
                && arranged && capture_frame_ready(last, animated_ready, Instant::now()) {
                if completion_scene {
                    if let Ok(evidence) = cx.update(|_, cx| view.read(cx).arrange_completion_scene_evidence()) {
                        eprintln!("tempest-scene-completion {evidence}");
                    }
                }
                if let Some(stamp) = fold_frame {
                    eprintln!("tempest-scene-fold-submitted {stamp:?}");
                }
                // The open install project still needs its root after the driver returns.
                if let Some(temporary) = install_fixture.take().map(|(temporary, _)| temporary)
                    && cx.update(|_, cx| {
                        let mut temporary = Some(temporary);
                        cx.on_app_quit(move |_| {
                            let temporary = temporary.take();
                            async move { drop(temporary) }
                        }).detach();
                    }).is_err() {
                    break;
                }
                // The open run project still needs its root after the driver returns.
                if let Some(temporary) = run_fixture.take().map(|(temporary, _)| temporary)
                    && cx.update(|_, cx| keep_chrome_fixture(temporary, cx)).is_err() {
                    break;
                }
                if let Some((temporary, _)) = test_debug_fixture.take()
                    && cx.update(|_, cx| keep_chrome_fixture(temporary, cx)).is_err()
                {
                    break;
                }
                let mut project_fixtures = [debug_fixture, test_fixture, quality_fixture, breakpoint_fixture, json_fixture]
                    .map(|fixture| fixture.map(|(temporary, _)| temporary));
                if project_fixtures.iter().any(Option::is_some)
                    && cx.update(|_, cx| {
                        // The open projects still need their roots after the driver returns.
                        cx.on_app_quit(move |_| {
                            let fixtures = std::mem::take(&mut project_fixtures);
                            async move { drop(fixtures) }
                        }).detach();
                    }).is_err() {
                    break;
                }
                if live_worker_root.is_some() {
                    let pid = cx.update(|_, cx| view.read(cx).eslint_worker_pid()).ok().flatten()
                        .expect("ESLint worker exited before the ready frame");
                    eprintln!("tempest-scene-eslint-worker pid={pid}");
                }
                if matches!(
                    web_scene,
                    Some(tempest_ui::state::web_scenes::WebScene::CssCompletionLive
                        | tempest_ui::state::web_scenes::WebScene::StylelintLive)
                )
                    && let Ok(Some(pid)) = cx.update(|_, cx| view.read(cx).stylelint_worker_pid())
                {
                    eprintln!("tempest-scene-stylelint-worker pid={pid}");
                }
                eprintln!("tempest-scene-ready pid={} window={id} scale={scale}", std::process::id());
                if prettier_live {
                    let _ = cx.update(|window, cx| {
                        window.dispatch_action(
                            tempest_ui::actions::action(tempest_ui::state::actions::ActionId::ReformatCode),
                            cx,
                        );
                    });
                }
                break;
            }
            if started.elapsed() >= Duration::from_secs(30) {
                if fold_scene.is_some() {
                    eprintln!("tempest-scene-fold-incomplete arranged={} matched={}", fold_arranged_at.is_some(), fold_frame.is_some());
                }
                let state = cx.update(|window, cx| {
                    let active = window.is_window_active();
                    if let Some(kind) = status_items_scene {
                        eprintln!("tempest-scene-status-items {}", view.update(cx, |view, cx| view.status_items_scene_evidence(kind, cx)));
                    }
                    let view=view.read(cx);
                    if completion_scene && completion_arranged { eprintln!("tempest-scene-incomplete active={} {}", window.is_window_active(), view.arrange_completion_scene_evidence()); }
                    format!("active={active} language-arranged={language_arranged} language-ready={language_ready} completion-arranged={completion_arranged} completion-ready={completion_ready} steps={steps_arranged} definition={definition_arranged} hover-arranged={diagnostic_hover_arranged} documents={} tree={} syntax={} server={} codes={:?} hover={} tabs={:?}",view.documents_ready(),view.tree_scene_ready(cx),view.active_syntax_ready(),view.language_server_settled(),view.active_diagnostic_codes(),view.diagnostic_hover_visible(),view.open_document_ids())
                });
                eprintln!("tempest-scene-failed: 30s timeout; waiting for submitted frame / idle redraws / window id: submitted={} window={window_number:?}; arranged={arranged} git-ready={git_ready} frame-age={:?}; state={state:?}", submitted.is_some(), submitted.map(|frame| frame.elapsed()));
                std::process::exit(1);
            }
            if cx.update(|_,_| ()).is_err() { break; }
        }
    }).detach();
}

fn arrange(
    scene: &tempest_ui::state::scenes::Scene,
    overlays: bool,
    view: &mut tempest_ui::foundation::Foundation,
    window: &mut Window,
    cx: &mut gpui::Context<tempest_ui::foundation::Foundation>,
) {
    use tempest_ui::state::scenes::Step;
    let root = || std::path::PathBuf::from(std::env::args_os().nth(1).expect("scene fixture root"));
    let react_source = refactor_gen_kind(scene).and_then(|kind| kind.react_source());
    for step in scene.steps {
        if features_main(scene) && base_step(step) == overlays {
            continue;
        }
        match step {
            Step::HoverDoc
            | Step::Signature
            | Step::Usages
            | Step::FileStructure
            | Step::FileStructureQuery
            | Step::WorkspaceSymbols
            | Step::Targets
            | Step::Problems
            | Step::Deprecated
            | Step::Completion => {}
            Step::FindBar
            | Step::Replace
            | Step::FindNoResults
            | Step::FindInvalidRegex
            | Step::FindInSelection => view.arrange_find(*step, window, cx),
            Step::MultiCaret => view.arrange_multi_caret(cx),
            Step::Occurrences => view.arrange_occurrences(window, cx),
            Step::SettingsError => view.arrange_settings_error(cx),
            Step::Palette
            | Step::QuickOpen
            | Step::RecentFiles
            | Step::GoToLine
            | Step::Switcher => view.arrange_picker(*step, window, cx),
            Step::NotFoundDocument => view.open_document(root().join("a.ts"), cx),
            Step::TreeNewFile
            | Step::TreeRename
            | Step::TreeRenameTelex
            | Step::TreeRenameError
            | Step::TrashPrompt
            | Step::RevealFile
            | Step::StatusFile
            | Step::StatusFileReadOnly
            | Step::TypeScriptPicker
            | Step::TypeScriptPickerUntrusted
            | Step::OpenRecentMenu
            | Step::DockEmpty
            | Step::DockTerminal
            | Step::DockTerminalUntrusted
            | Step::DockTerminalTelex
            | Step::DockTerminalSelection
            | Step::DockTerminalDebuggerOffer
            | Step::RunRunning
            | Step::RunFailed
            | Step::NpmScripts
            | Step::NpmScriptsUntrusted
            | Step::RunDialogScript
            | Step::RunDialogCommandInvalid
            | Step::RunDialogTelex
            | Step::RunSelectorMenu
            | Step::RunDevServer
            | Step::Services => {
                view.start_workbench_scene(*step, crate::menus::refresh, window, cx)
            }
            Step::SyntaxTsx => view.open_document(root().join("src/view.tsx"), cx),
            Step::LargeFile => view.open_document(root().join("perf/huge.js"), cx),
            Step::ProjectMenu => view.arrange_project_menu(cx),
            Step::HoverRun => view.hover_tooltip_when_laid_out("toolbar-run", cx),
            Step::TreeMenu => view.arrange_tree_menu(cx),
            Step::EditorMenu => view.arrange_editor_menu(window, cx),
            Step::TabMenu => view.arrange_tab_menu(cx),
            Step::MainDocuments => view.arrange_documents(false, cx),
            Step::Quit => view.arrange_quit(cx),
            Step::SaveConflict => view.arrange_save_conflict(cx),
            Step::DirtyClose => {
                if let Some(id) = view.open_document_ids().first().copied() {
                    view.close_document(id, cx);
                }
            }
            Step::ToggleProject => view.toggle_project(window, cx),
            Step::ShowShell => view.show_shell(cx),
            Step::MainTree if react_source.is_some() => {
                view.arrange_tree(
                    tempest_ui::tree::TreeScene::ReactSource(react_source.unwrap()),
                    cx,
                );
            }
            Step::MainTree => view.arrange_tree(tempest_ui::tree::TreeScene::Main, cx),
            Step::StressTree => view.arrange_tree(tempest_ui::tree::TreeScene::Stress, cx),
            Step::LongNameTree => view.arrange_tree(tempest_ui::tree::TreeScene::LongName, cx),
            Step::FocusEditor => view.focus_editor(window, cx),
            Step::HoverBack => view.hover_tooltip_when_laid_out("back", cx),
            Step::ShowSpecimen => view.show_specimen(cx),
            Step::Fold(_) => {}
            Step::Git(_) => {}
            Step::Search(_) => {}
            Step::Debug(_) => {}
            Step::Tests(_) => {}
            Step::Chrome(_) => {}
            Step::Refactor(_) => {}
            Step::Quality(_) => {}
            Step::PrettierLive => view.open_document(root().join("prettier.ts"), cx),
            Step::Breakpoints(_) => {}
            Step::Json(_) => {}
            Step::Nav(_) => {}
            Step::Insight(_) => {}
            Step::View(_) => {}
            Step::HistoryRun(_) => {}
            Step::About => view.request_about(cx),
            Step::Assist(_) => {}
            Step::UntrackedStatusNote => view.arrange_untracked_status_scene(cx),
            Step::Analysis(_) => {}
            Step::RefactorGen(_) => {}
            Step::Web(kind) => view.arrange_tree(tempest_ui::tree::TreeScene::Web(kind.file()), cx),
            Step::TestDebug(_) => {}
            Step::NavWorkbench(_) => {}
            Step::Scopes(_) => {}
            Step::StatusItems(_) => {}
            Step::Python(kind) => {
                view.arrange_tree(tempest_ui::tree::TreeScene::Python(kind.file()), cx);
            }
            Step::Frameworks(kind) => {
                if matches!(
                    kind,
                    tempest_ui::state::frameworks_scenes::FrameworksScene::SvelteKitRouteMarkers
                ) {
                    view.arrange_tree(tempest_ui::tree::TreeScene::SvelteKitRoutes, cx);
                    continue;
                }
                view.arrange_tree(tempest_ui::tree::TreeScene::Frameworks(kind.file()), cx);
            }
            Step::Rust(kind) => {
                view.arrange_tree(tempest_ui::tree::TreeScene::Rust(kind.file()), cx)
            }
            Step::AgentChat(_) => {}
        }
    }
}

fn test_gutter_fixture() -> std::io::Result<(tempfile::TempDir, std::path::PathBuf)> {
    use tempest_ui::test_scenes::{GUTTER_FILE, GUTTER_SOURCE};
    use tempest_ui::test_scenes::{RESULTS_FILE, RESULTS_SOURCE};

    let temporary = tempfile::Builder::new()
        .prefix("tempest-test-scene-")
        .tempdir()?;
    let root = temporary.path().canonicalize()?;
    std::fs::write(root.join(GUTTER_FILE), GUTTER_SOURCE)?;
    std::fs::write(root.join(RESULTS_FILE), RESULTS_SOURCE)?;
    Ok((temporary, root))
}

fn test_subject_fixture(root: &std::path::Path) -> std::io::Result<()> {
    use tempest_ui::test_scenes::{
        SUBJECT_FILE, SUBJECT_SOURCE, SUBJECT_SPEC_FILE, SUBJECT_SPEC_SOURCE,
    };

    std::fs::write(root.join(SUBJECT_FILE), SUBJECT_SOURCE)?;
    std::fs::write(root.join(SUBJECT_SPEC_FILE), SUBJECT_SPEC_SOURCE)
}

fn fold_fixture(kind: FoldScene) -> (Option<tempfile::TempDir>, std::path::PathBuf) {
    use FoldScene::*;

    let (name, source) = match kind {
        ChevronsHover | Diagnostic => {
            let root = std::path::PathBuf::from(std::env::args_os().nth(1).expect("scene fixture"));
            return (None, root.join("src/session/store.ts"));
        }
        Collapsed | Zoom => (
            "folding.ts",
            r#"function join(items: string[]) {
  return items.join(", ");
}

const options = {
  limit: 12,
  suffix: " more",
}

function render(items: string[]) {
  if (items.length > options.limit) {
    return join(items.slice(0, options.limit)) + options.suffix;
  } else {
    return join(items);
  }
}
"#,
        ),
        CloserOnBodyRow => (
            "folding.ts",
            "function run() {\n  prepare();\n  foo(); }\nconst completed = true;\n",
        ),
        Nested => (
            "folding.ts",
            r#"function collect(entries: string[]) {
  const names: string[] = [];
  for (const entry of entries) {
    names.push(entry.trim());
  }
  return names;
}

function next() {
  return collect(["Session"]);
}
"#,
        ),
        JsxImportsComment => (
            "view.tsx",
            r#"import {
  type Session,
} from "./types";
import { logger } from "../util/log";

/**
 * Summarizes the active session.
 */
export const view = <div>
  <span>Active session</span>
</div>
"#,
        ),
        Selection | Telex | CaretPlaceholder => (
            "folding.ts",
            r#"const title = "Session";
function openSession() {
  const active = title.toLowerCase();
  return active;
}
const caption = title;
console.log(caption);
"#,
        ),
    };
    let directory = tempfile::tempdir().expect("fold scene scratch directory");
    let path = directory.path().join(name);
    std::fs::write(&path, source).expect("fold scene source");
    (Some(directory), path)
}

fn workbench_step(
    scene: &tempest_ui::state::scenes::Scene,
) -> Option<tempest_ui::state::scenes::Step> {
    use tempest_ui::state::scenes::Step;
    scene.steps.iter().copied().find(|step| {
        matches!(
            step,
            Step::TreeNewFile
                | Step::TreeRename
                | Step::TreeRenameTelex
                | Step::TreeRenameError
                | Step::TrashPrompt
                | Step::RevealFile
                | Step::StatusFile
                | Step::StatusFileReadOnly
                | Step::TypeScriptPicker
                | Step::TypeScriptPickerUntrusted
                | Step::OpenRecentMenu
                | Step::DockEmpty
                | Step::DockTerminal
                | Step::DockTerminalUntrusted
                | Step::DockTerminalTelex
                | Step::DockTerminalSelection
                | Step::DockTerminalDebuggerOffer
                | Step::RunRunning
                | Step::RunFailed
                | Step::NpmScripts
                | Step::NpmScriptsUntrusted
                | Step::RunDialogScript
                | Step::RunDialogCommandInvalid
                | Step::RunDialogTelex
                | Step::RunSelectorMenu
                | Step::RunDevServer
                | Step::Services
        )
    })
}

fn workbench_trusted(step: tempest_ui::state::scenes::Step) -> bool {
    use tempest_ui::state::scenes::Step;
    matches!(
        step,
        Step::StatusFile
            | Step::StatusFileReadOnly
            | Step::TypeScriptPicker
            | Step::DockEmpty
            | Step::DockTerminal
            | Step::DockTerminalTelex
            | Step::DockTerminalSelection
            | Step::DockTerminalDebuggerOffer
            | Step::RunRunning
            | Step::RunFailed
            | Step::NpmScripts
            | Step::RunSelectorMenu
            | Step::RunDevServer
            | Step::Services
    )
}

fn language_step(
    scene: &tempest_ui::state::scenes::Scene,
) -> Option<tempest_ui::state::scenes::Step> {
    use tempest_ui::state::scenes::Step;
    scene.steps.iter().copied().find(|step| {
        matches!(
            step,
            Step::HoverDoc
                | Step::Signature
                | Step::Usages
                | Step::FileStructure
                | Step::FileStructureQuery
                | Step::WorkspaceSymbols
                | Step::Targets
                | Step::Problems
                | Step::Deprecated
        )
    })
}

fn arrange_language_scene(
    step: tempest_ui::state::scenes::Step,
    view: &mut tempest_ui::foundation::Foundation,
    window: &mut Window,
    cx: &mut gpui::Context<tempest_ui::foundation::Foundation>,
) -> bool {
    use tempest_ui::state::scenes::Step;
    match step {
        Step::HoverDoc | Step::Deprecated => {
            view.arrange_hover_scene(step == Step::Deprecated, window, cx)
        }
        Step::Signature => view.arrange_signature_scene(cx),
        Step::Usages => view.arrange_usages_scene(window, cx),
        Step::FileStructure | Step::FileStructureQuery | Step::WorkspaceSymbols | Step::Targets => {
            view.arrange_symbols_scene(step, window, cx)
        }
        Step::Problems => view.arrange_problems_scene(cx),
        _ => false,
    }
}

fn language_scene_ready(
    step: tempest_ui::state::scenes::Step,
    view: &tempest_ui::foundation::Foundation,
) -> bool {
    use tempest_ui::state::scenes::Step;
    match step {
        Step::HoverDoc => view.arrange_hover_scene_ready(false),
        Step::Deprecated => {
            view.arrange_hover_scene_ready(true) && view.arrange_problems_scene_ready(true)
        }
        Step::Signature => view.arrange_signature_scene_ready(),
        Step::Usages => view.arrange_usages_scene_ready(),
        Step::FileStructure | Step::FileStructureQuery | Step::WorkspaceSymbols | Step::Targets => {
            view.arrange_symbols_scene_ready(step)
        }
        Step::Problems => view.arrange_problems_scene_ready(false),
        _ => false,
    }
}

fn find_step(scene: &tempest_ui::state::scenes::Scene) -> Option<tempest_ui::state::scenes::Step> {
    use tempest_ui::state::scenes::Step;
    scene.steps.iter().copied().find(|step| {
        matches!(
            step,
            Step::FindBar
                | Step::Replace
                | Step::FindNoResults
                | Step::FindInvalidRegex
                | Step::FindInSelection
        )
    })
}

fn features_picker(scene: &tempest_ui::state::scenes::Scene) -> bool {
    use tempest_ui::state::scenes::Step;
    scene.steps.iter().any(|step| {
        matches!(
            step,
            Step::Palette | Step::QuickOpen | Step::RecentFiles | Step::GoToLine | Step::Switcher
        )
    })
}
fn caret_scene_ready(
    scene: &tempest_ui::state::scenes::Scene,
    view: &tempest_ui::foundation::Foundation,
) -> bool {
    match scene.name {
        "multi-caret" => view.editor_selection_count() == 3,
        "occurrences" => view.arrange_occurrences_ready(),
        _ => true,
    }
}
fn capture_frame_ready(submitted: Instant, animated_ready: Option<Instant>, now: Instant) -> bool {
    let settle_since = animated_ready.unwrap_or(submitted);
    submitted >= settle_since && now.duration_since(settle_since) >= Duration::from_millis(100)
}

fn features_main(scene: &tempest_ui::state::scenes::Scene) -> bool {
    scene.name != "dialog-trust"
        && scene
            .steps
            .contains(&tempest_ui::state::scenes::Step::MainDocuments)
        && nav_kind(scene).is_none()
}
fn base_step(step: &tempest_ui::state::scenes::Step) -> bool {
    use tempest_ui::state::scenes::Step;
    matches!(
        step,
        Step::ShowShell | Step::MainTree | Step::MainDocuments | Step::FocusEditor
    )
}

fn breakpoint_kind(scene: &Scene) -> Option<tempest_ui::state::scenes::BreakpointScene> {
    scene.steps.iter().find_map(|step| match step {
        Step::Breakpoints(kind) => Some(*kind),
        _ => None,
    })
}

fn json_kind(scene: &Scene) -> Option<tempest_ui::state::scenes::JsonScene> {
    scene.steps.iter().find_map(|step| match step {
        Step::Json(kind) => Some(*kind),
        _ => None,
    })
}

fn nav_kind(scene: &Scene) -> Option<tempest_ui::state::scenes::NavScene> {
    scene.steps.iter().find_map(|step| match step {
        Step::Nav(kind) => Some(*kind),
        _ => None,
    })
}

fn insight_kind(scene: &Scene) -> Option<tempest_ui::state::scenes::InsightScene> {
    scene.steps.iter().find_map(|step| match step {
        Step::Insight(kind) => Some(*kind),
        _ => None,
    })
}

fn view_kind(scene: &Scene) -> Option<tempest_ui::state::scenes::ViewScene> {
    scene.steps.iter().find_map(|step| match step {
        Step::View(kind) => Some(*kind),
        _ => None,
    })
}

fn history_run_kind(
    scene: &Scene,
) -> Option<tempest_ui::state::history_run_scenes::HistoryRunScene> {
    scene.steps.iter().find_map(|step| match step {
        Step::HistoryRun(kind) => Some(*kind),
        _ => None,
    })
}

fn install_notice_scene(
    kind: Option<tempest_ui::state::history_run_scenes::HistoryRunScene>,
) -> bool {
    use tempest_ui::state::history_run_scenes::HistoryRunScene;
    matches!(
        kind,
        Some(HistoryRunScene::InstallNotice | HistoryRunScene::InstallNoticeRightDock)
    )
}

fn assist_kind(scene: &Scene) -> Option<tempest_ui::state::scenes::AssistScene> {
    scene.steps.iter().find_map(|step| match step {
        Step::Assist(kind) => Some(*kind),
        _ => None,
    })
}

fn analysis_kind(scene: &Scene) -> Option<tempest_ui::state::scenes::AnalysisScene> {
    scene.steps.iter().find_map(|step| match step {
        Step::Analysis(kind) => Some(*kind),
        _ => None,
    })
}

fn advance_analysis_scene(
    kind: tempest_ui::state::scenes::AnalysisScene,
    view: &mut Foundation,
    window: &mut Window,
    cx: &mut gpui::Context<Foundation>,
) -> bool {
    if !view.tree_scene_ready(cx) {
        return false;
    }
    if !view.analysis_scene_ready(kind) {
        view.arrange_analysis_scene(kind, window, cx);
    }
    view.analysis_scene_ready(kind)
}

fn refactor_gen_kind(
    scene: &Scene,
) -> Option<tempest_ui::state::refactor_gen_scenes::RefactorGenScene> {
    scene.steps.iter().find_map(|step| match step {
        Step::RefactorGen(kind) => Some(*kind),
        _ => None,
    })
}

fn advance_refactor_gen_scene(
    kind: tempest_ui::state::refactor_gen_scenes::RefactorGenScene,
    view: &mut Foundation,
    window: &mut Window,
    cx: &mut gpui::Context<Foundation>,
) -> bool {
    if !view.tree_scene_ready(cx) {
        return false;
    }
    if !view.refactor_gen_scene_ready(kind) {
        view.arrange_refactor_gen_scene(kind, window, cx);
    }
    view.refactor_gen_scene_ready(kind)
}

fn web_kind(scene: &Scene) -> Option<tempest_ui::state::web_scenes::WebScene> {
    scene.steps.iter().find_map(|step| match step {
        Step::Web(kind) => Some(*kind),
        _ => None,
    })
}

fn advance_web_scene(
    kind: tempest_ui::state::web_scenes::WebScene,
    view: &mut Foundation,
    window: &mut Window,
    cx: &mut gpui::Context<Foundation>,
) -> bool {
    if !view.tree_scene_ready(cx) {
        return false;
    }
    if view.web_scene_ready(kind) {
        if kind == tempest_ui::state::web_scenes::WebScene::CssDefinitionChooser {
            view.arrange_web_scene(kind, window, cx);
        }
        return true;
    }
    view.arrange_web_scene(kind, window, cx);
    view.web_scene_ready(kind)
}

fn nav_workbench_kind(scene: &Scene) -> Option<tempest_ui::state::scenes::NavWorkbenchScene> {
    scene.steps.iter().find_map(|step| match step {
        Step::NavWorkbench(kind) => Some(*kind),
        _ => None,
    })
}

fn nav_workbench_trusted(kind: Option<tempest_ui::state::scenes::NavWorkbenchScene>) -> bool {
    use tempest_ui::state::scenes::NavWorkbenchScene::*;

    matches!(
        kind,
        Some(NavigationBar | NavigationBarDropdown | NavigationBarFilterTelex)
            | Some(NavigationBarFocused)
            | Some(ScratchEditor)
            | Some(CodeVision | CodeVisionSoftWrap)
            | Some(CodeVisionUsages | CodeVisionImplementations)
    )
}

fn advance_nav_workbench_scene(
    kind: tempest_ui::state::scenes::NavWorkbenchScene,
    tree_required: bool,
    view: &mut Foundation,
    window: &mut Window,
    cx: &mut gpui::Context<Foundation>,
) -> bool {
    if tree_required && !view.tree_scene_ready(cx) {
        return false;
    }
    if kind == tempest_ui::state::scenes::NavWorkbenchScene::ScratchesTree {
        let ready = |view: &Foundation, cx: &gpui::App| {
            view.nav_workbench_scene_ready(kind) && view.scratches_tree_painted(cx)
        };
        if !ready(view, cx) {
            view.arrange_nav_workbench_scene(kind, window, cx);
        }
        return ready(view, cx);
    }
    if kind == tempest_ui::state::scenes::NavWorkbenchScene::CodeVisionImplementations {
        // Opening the target list starts its filter caret after the asynchronous reply.
        view.arrange_nav_workbench_scene(kind, window, cx);
        return view.nav_workbench_scene_ready(kind);
    }
    if !view.nav_workbench_scene_ready(kind) {
        view.arrange_nav_workbench_scene(kind, window, cx);
    }
    view.nav_workbench_scene_ready(kind)
}

fn frameworks_kind(scene: &Scene) -> Option<tempest_ui::state::frameworks_scenes::FrameworksScene> {
    scene.steps.iter().find_map(|step| match step {
        Step::Frameworks(kind) => Some(*kind),
        _ => None,
    })
}

fn advance_frameworks_scene(
    kind: tempest_ui::state::frameworks_scenes::FrameworksScene,
    view: &mut Foundation,
    window: &mut Window,
    cx: &mut gpui::Context<Foundation>,
) -> bool {
    if !view.tree_scene_ready(cx) {
        return false;
    }
    if !view.frameworks_scene_ready(kind) {
        view.arrange_frameworks_scene(kind, window, cx);
    }
    view.frameworks_scene_ready(kind)
}

fn rust_kind(scene: &Scene) -> Option<tempest_ui::state::rust_scenes::RustScene> {
    scene.steps.iter().find_map(|step| match step {
        Step::Rust(kind) => Some(*kind),
        _ => None,
    })
}

fn agent_chat_kind(scene: &Scene) -> Option<AgentChatScene> {
    scene.steps.iter().find_map(|step| match step {
        Step::AgentChat(kind) => Some(*kind),
        _ => None,
    })
}

fn advance_rust_scene(
    kind: tempest_ui::state::rust_scenes::RustScene,
    view: &mut Foundation,
    window: &mut Window,
    cx: &mut gpui::Context<Foundation>,
) -> bool {
    if !view.tree_scene_ready(cx) {
        return false;
    }
    if !view.rust_scene_ready(kind) {
        view.arrange_rust_scene(kind, window, cx);
    }
    view.rust_scene_ready(kind)
}

fn scopes_kind(scene: &Scene) -> Option<tempest_ui::state::scenes::ScopesScene> {
    scene.steps.iter().find_map(|step| match step {
        Step::Scopes(kind) => Some(*kind),
        _ => None,
    })
}

fn advance_scopes_scene(
    kind: tempest_ui::state::scenes::ScopesScene,
    view: &mut Foundation,
    window: &mut Window,
    cx: &mut gpui::Context<Foundation>,
) -> bool {
    if !view.tree_scene_ready(cx) {
        return false;
    }
    if !view.scopes_scene_ready(kind) {
        view.arrange_scopes_scene(kind, window, cx);
    }
    view.scopes_scene_ready(kind)
}

fn status_items_kind(scene: &Scene) -> Option<tempest_ui::state::scenes::StatusItemsScene> {
    scene.steps.iter().find_map(|step| match step {
        Step::StatusItems(kind) => Some(*kind),
        _ => None,
    })
}

fn advance_status_items_scene(
    kind: tempest_ui::state::scenes::StatusItemsScene,
    view: &mut Foundation,
    window: &mut Window,
    cx: &mut gpui::Context<Foundation>,
) -> bool {
    if !view.tree_scene_ready(cx) {
        return false;
    }
    if !view.status_items_scene_ready(kind, cx) {
        view.arrange_status_items_scene(kind, window, cx);
    }
    view.status_items_scene_ready(kind, cx)
}

fn python_kind(scene: &Scene) -> Option<tempest_ui::state::python_scenes::PythonScene> {
    scene.steps.iter().find_map(|step| match step {
        Step::Python(kind) => Some(*kind),
        _ => None,
    })
}

fn advance_python_scene(
    kind: tempest_ui::state::python_scenes::PythonScene,
    view: &mut Foundation,
    window: &mut Window,
    cx: &mut gpui::Context<Foundation>,
) -> bool {
    if !view.tree_scene_ready(cx) {
        return false;
    }
    if !view.python_scene_ready(kind) {
        view.arrange_python_scene(kind, window, cx);
    }
    view.python_scene_ready(kind)
}

pub fn chrome_kind(scene: &Scene) -> Option<ChromeScene> {
    scene.steps.iter().find_map(|step| match step {
        Step::Chrome(kind) => Some(*kind),
        _ => None,
    })
}

fn advance_chrome_scene(
    kind: ChromeScene,
    view: &mut Foundation,
    window: &mut Window,
    cx: &mut gpui::Context<Foundation>,
) -> bool {
    if kind.is_welcome() {
        return view.arrange_chrome_scene(kind, window, cx);
    }
    if view.trust_dialog_visible() {
        view.answer_folder_trust(true, cx);
    }
    view.server_trust() == Some(true) && view.arrange_chrome_scene(kind, window, cx)
}

pub fn keep_chrome_fixture(temporary: tempfile::TempDir, cx: &mut App) {
    let mut temporary = Some(temporary);
    cx.on_app_quit(move |_| {
        let temporary = temporary.take();
        async move { drop(temporary) }
    })
    .detach();
}

pub fn chrome_fixture(kind: ChromeScene) -> io::Result<Option<(tempfile::TempDir, PathBuf)>> {
    let (temporary, root) = match kind {
        ChromeScene::NpmScriptsManagers | ChromeScene::RunConfigManager => {
            package_manager_fixture()?
        }
        ChromeScene::HeaderWidgets
        | ChromeScene::HeaderNarrow
        | ChromeScene::HeaderOverflowMenu
        | ChromeScene::HeaderProjectMenu
        | ChromeScene::HeaderRunning => header_fixture(kind)?,
        ChromeScene::Welcome | ChromeScene::WelcomeSearch | ChromeScene::WelcomeEmpty => {
            return Ok(None);
        }
        ChromeScene::DocksThreeSides | ChromeScene::StripeMoveMenu | ChromeScene::DockMaximized => {
            package_manager_fixture()?
        }
    };
    Ok(Some((temporary, root)))
}

fn package_manager_fixture() -> io::Result<(tempfile::TempDir, PathBuf)> {
    let temporary = tempfile::Builder::new()
        .prefix("tempest-chrome-scene-")
        .tempdir()?;
    let root = temporary.path().canonicalize()?.join("frontend-workspace");
    fs::create_dir_all(root.join(".tempest"))?;
    fs::write(
        root.join("package.json"),
        r#"{"name":"frontend-workspace","workspaces":["packages/web","packages/design","packages/tools"]}"#,
    )?;
    for (name, manager, script) in [
        ("web", "pnpm@10.0.0", "dev"),
        ("design", "yarn@4.0.0", "build"),
        ("tools", "npm@11.0.0", "check"),
    ] {
        let package = root.join("packages").join(name);
        fs::create_dir_all(&package)?;
        fs::write(
            package.join("package.json"),
            format!(
                r#"{{"name":"{name}","packageManager":"{manager}","scripts":{{"{script}":"node --version"}}}}"#
            ),
        )?;
    }
    fs::write(
        root.join(".tempest/run.json"),
        r#"{"configurations":[{"name":"Build design","type":"script","package":"packages/design","script":"build"}]}"#,
    )?;
    Ok((temporary, root))
}

fn header_fixture(kind: ChromeScene) -> io::Result<(tempfile::TempDir, PathBuf)> {
    let temporary = tempfile::Builder::new()
        .prefix("tempest-header-scene-")
        .tempdir()?;
    let narrow = matches!(
        kind,
        ChromeScene::HeaderNarrow | ChromeScene::HeaderOverflowMenu
    );
    let (folder, branch, configuration) = if narrow {
        (
            "international-frontend-workspace-with-a-long-project-name",
            "feature/internationalize-the-frontend-workspace-header",
            "Start the international frontend development server",
        )
    } else {
        ("atlas-web", "feature/header", "Development server")
    };
    let root = temporary.path().canonicalize()?.join(folder);
    crate::git_fixture::build_header(&root, branch)?;
    fs::create_dir(root.join(".tempest"))?;
    fs::write(
        root.join(".tempest/run.json"),
        format!(
            r#"{{"configurations":[{{"name":"{configuration}","type":"command","command":"exec /bin/sleep 120","cwd":"."}}]}}"#
        ),
    )?;
    Ok((temporary, root))
}

fn quality_fixture(
    kind: tempest_ui::state::quality_scenes::QualityScene,
) -> std::io::Result<(tempfile::TempDir, std::path::PathBuf)> {
    if matches!(
        kind,
        tempest_ui::state::quality_scenes::QualityScene::SaveActions(_)
    ) {
        return save_actions_fixture();
    }
    let temporary = tempfile::Builder::new()
        .prefix("tempest-problems-")
        .tempdir()?;
    let root = temporary.path().canonicalize()?;
    tempest_ui::quality_scenes::prepare_problems_fixture(&root)?;
    Ok((temporary, root))
}

fn save_actions_fixture() -> std::io::Result<(tempfile::TempDir, std::path::PathBuf)> {
    let temporary = tempfile::Builder::new()
        .prefix("tempest-save-actions-")
        .tempdir()?;
    let root = temporary.path().canonicalize()?;
    tempest_ui::quality_scenes::prepare_save_actions_fixture(&root)?;
    Ok((temporary, root))
}

fn install_scene_fixture(source: &std::path::Path) -> io::Result<(tempfile::TempDir, PathBuf)> {
    let temporary = tempfile::Builder::new()
        .prefix("tempest-install-scene-")
        .tempdir()?;
    // Keep the supplied project's name for the tree root and window title.
    let name = source.file_name().unwrap_or("project".as_ref());
    let root = temporary.path().canonicalize()?.join(name);
    tempest_ui::history_run_scenes::prepare_install_notice_fixture(source, &root)?;
    Ok((temporary, root))
}

fn run_scene_fixture(
    kind: tempest_ui::state::history_run_scenes::HistoryRunScene,
    source: &std::path::Path,
) -> io::Result<(tempfile::TempDir, PathBuf)> {
    let temporary = tempfile::Builder::new()
        .prefix("tempest-run-scene-")
        .tempdir()?;
    // Keep the supplied project's name for the tree root and window title.
    let name = source.file_name().unwrap_or("project".as_ref());
    let root = temporary.path().canonicalize()?.join(name);
    tempest_ui::history_run_scenes::prepare_run_scene_fixture(kind, source, &root)?;
    Ok((temporary, root))
}

fn about_frame_ready(
    visible: bool,
    visible_at: &mut Option<Instant>,
    submitted: Option<Instant>,
    request_frame: impl FnOnce(),
) -> bool {
    if !visible {
        *visible_at = None;
        return false;
    }
    let visible_at = *visible_at.get_or_insert_with(|| {
        let now = Instant::now();
        request_frame();
        now
    });
    submitted.is_some_and(|painted| painted >= visible_at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_progress_can_capture_a_recent_frame_after_arrangement() {
        let ready = Instant::now();
        let submitted = ready + Duration::from_millis(112);
        let now = ready + Duration::from_millis(120);
        assert!(capture_frame_ready(submitted, Some(ready), now));
        assert!(!capture_frame_ready(submitted, None, now));
        assert!(!capture_frame_ready(
            ready - Duration::from_millis(1),
            Some(ready),
            now
        ));
        assert!(!capture_frame_ready(
            ready,
            Some(ready),
            ready + Duration::from_millis(99)
        ));
    }

    #[gpui::test]
    fn completion_scenes_are_not_ready_without_a_document(cx: &mut gpui::TestAppContext) {
        use tempest_ui::{foundation::Foundation, state::theme::Appearance, theme_adapter};
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_global(theme_adapter::ThemeAdapter::new(Appearance::Dark));
            theme_adapter::register_fonts(cx);
        });
        let window = cx.add_window(Foundation::new);
        for name in [
            "completion-member",
            "completion-doc",
            "completion-doc-narrow",
            "completion-flip",
            "completion-with-signature",
            "completion-auto-import",
            "completion-deprecated",
            "completion-long",
            "completion-telex",
            "completion-multi-caret",
            "snippet-session",
            "completion-tsx",
            "completion-empty",
        ] {
            let scene = tempest_ui::state::scenes::find(name).unwrap();
            assert!(
                scene
                    .steps
                    .contains(&tempest_ui::state::scenes::Step::Completion)
            );
            window
                .update(cx, |view, window, cx| {
                    assert!(
                        !view.arrange_completion_scene_ready(name, window, cx),
                        "{name}"
                    );
                })
                .unwrap();
        }
    }

    #[gpui::test]
    fn language_scenes_wait_for_applied_answers(cx: &mut gpui::TestAppContext) {
        use tempest_ui::{foundation::Foundation, state::theme::Appearance, theme_adapter};
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_global(theme_adapter::ThemeAdapter::new(Appearance::Dark));
            theme_adapter::register_fonts(cx);
        });
        let window = cx.add_window(Foundation::new);
        let view = window.root(cx).unwrap();
        for name in [
            "hover-doc",
            "signature",
            "usages",
            "file-structure",
            "file-structure-query",
            "workspace-symbols",
            "targets",
            "problems",
            "deprecated",
        ] {
            let scene = tempest_ui::state::scenes::find(name).unwrap();
            let step = language_step(scene).expect("language scene step");
            assert!(features_main(scene), "{name}");
            assert!(
                !base_step(&step),
                "{name}: request must follow the definition"
            );
            assert!(
                !view.read_with(cx, |view, _| language_scene_ready(step, view)),
                "{name}: no server answer has applied"
            );
        }
    }

    #[gpui::test]
    fn find_scenes_wait_for_applied_results_and_arrange_the_mock_state(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::EntityInputHandler;
        use tempest_ui::{foundation::Foundation, state::theme::Appearance, theme_adapter};
        cx.executor().allow_parking();
        let directory = tempfile::tempdir().unwrap();
        let source = include_str!("../../../fixtures/ts-sample/src/session/store.ts");
        let path = directory.path().join("store.ts");
        std::fs::write(&path, source).unwrap();
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_global(theme_adapter::ThemeAdapter::new(Appearance::Dark));
            theme_adapter::register_fonts(cx);
            cx.bind_keys(tempest_ui::actions::key_bindings(cx));
        });
        for name in [
            "find-bar",
            "replace",
            "find-no-results",
            "find-invalid-regex",
            "find-in-selection",
        ] {
            let scene = tempest_ui::state::scenes::find(name).unwrap();
            let step = find_step(scene).expect("find scene step");
            assert!(features_main(scene));
            assert!(!base_step(&step));
            let window = cx.add_window(|window, cx| {
                let mut view = Foundation::new(window, cx);
                view.open_document(path.clone(), cx);
                view.focus_editor(window, cx);
                view
            });
            let view = window.root(cx).unwrap();
            cx.run_until_parked();
            let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
            visual.update(|window, cx| {
                view.update(cx, |view, cx| {
                    assert!(!view.arrange_find_ready(step, window, cx));
                    view.arrange_find(step, window, cx);
                    assert!(
                        !view.arrange_find_ready(step, window, cx),
                        "{name}: results have not applied"
                    );
                })
            });
            visual.run_until_parked();
            visual.update(|window, cx| {
                view.update(cx, |view, cx| {
                    assert!(view.arrange_find_ready(step, window, cx), "{name}");
                    assert!(
                        view.arrange_find_ready(step, window, cx),
                        "{name}: repeat readiness must not navigate again"
                    );
                })
            });
            if name == "find-bar" {
                visual.simulate_keystrokes("cmd-a");
                visual.simulate_input("session");
                visual.run_until_parked();
                visual.update(|window, cx| {
                    view.update(cx, |view, cx| {
                        assert_eq!(
                            view.text_for_range(0..usize::MAX, &mut None, window, cx)
                                .as_deref(),
                            Some("session")
                        );
                        assert!(view.arrange_find_ready(step, window, cx));
                        view.replace_and_mark_text_in_range(None, "x", None, window, cx);
                        assert!(
                            !view.arrange_find_ready(step, window, cx),
                            "old count cannot make a new query ready"
                        );
                    })
                });
            }
            visual.update(|window, cx| {
                view.update(cx, |view, cx| {
                    // The platform handler resolves to the focused field until
                    // focus returns to the editor; inspect document selections there.
                    view.focus_editor(window, cx);
                    let selection = view.selected_text_range(false, window, cx).unwrap().range;
                    match name {
                        "replace" => {
                            let start = source.find("if (cached)").unwrap() + "if (".len();
                            assert_eq!(selection, start..start + "cached".len());
                        }
                        "find-in-selection" => {
                            let start = source.find("this.options.retries").unwrap();
                            assert_eq!(selection, start..start + "this".len());
                        }
                        _ => {
                            let start = source.find("/** Default").unwrap();
                            assert_eq!(selection, start..start);
                        }
                    }
                })
            });
            visual.run_until_parked();
            assert!(visual.debug_bounds("find-bar").is_some());
            assert!(visual.debug_bounds("find-counter").is_some());
            assert_eq!(
                visual.debug_bounds("replace-row").is_some(),
                name == "replace"
            );
        }
    }

    #[gpui::test]
    fn caret_scenes_require_their_arranged_selection_state(cx: &mut gpui::TestAppContext) {
        use gpui::EntityInputHandler;
        use tempest_ui::{foundation::Foundation, state::theme::Appearance, theme_adapter};
        cx.executor().allow_parking();
        let directory = tempfile::tempdir().unwrap();
        let source = include_str!("../../../fixtures/ts-sample/src/session/store.ts");
        let path = directory.path().join("store.ts");
        std::fs::write(&path, source).unwrap();
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_global(theme_adapter::ThemeAdapter::new(Appearance::Dark));
            theme_adapter::register_fonts(cx);
        });
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.open_document(path, cx);
            view.focus_editor(window, cx);
            view
        });
        let view = window.root(cx).unwrap();
        cx.run_until_parked();
        let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
        visual.update(|window, cx| {
            view.update(cx, |view, cx| {
                for (name, step) in [
                    ("multi-caret", tempest_ui::state::scenes::Step::MultiCaret),
                    ("occurrences", tempest_ui::state::scenes::Step::Occurrences),
                ] {
                    let scene = tempest_ui::state::scenes::find(name).unwrap();
                    assert!(features_main(scene));
                    assert!(scene.steps.contains(&step));
                    assert!(!base_step(&step));
                    assert!(!caret_scene_ready(scene, view));
                    match step {
                        tempest_ui::state::scenes::Step::MultiCaret => {
                            view.arrange_multi_caret(cx);
                            let head = source.find("this.#cache.set").unwrap();
                            assert_eq!(
                                view.selected_text_range(false, window, cx).unwrap().range,
                                head..head
                            );
                        }
                        _ => {
                            view.arrange_occurrences(window, cx);
                            let start = source.find("get(id)").unwrap() + "get(".len();
                            assert_eq!(
                                view.selected_text_range(false, window, cx).unwrap().range,
                                start..start + "id".len()
                            );
                        }
                    }
                    assert!(caret_scene_ready(scene, view));
                    view.set_selected_text_range(0..0, window, cx);
                    assert!(!caret_scene_ready(scene, view));
                }
            });
        });
    }

    #[gpui::test]
    fn settings_error_scene_loads_invalid_file_before_opening_the_settings_tab(
        cx: &mut gpui::TestAppContext,
    ) {
        use tempest_ui::{foundation::Foundation, state::theme::Appearance, theme_adapter};
        cx.executor().allow_parking();
        let directory = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_global(theme_adapter::ThemeAdapter::new(Appearance::Dark));
            theme_adapter::register_fonts(cx);
        });
        let window = cx.add_window(|window, cx| {
            Foundation::with_settings(window, cx, directory.path().into(), Ok(Default::default()))
        });
        let view = window.root(cx).unwrap();
        view.update(cx, |view, cx| {
            assert!(!view.arrange_settings_error_ready());
            view.arrange_settings_error(cx);
            assert!(
                !view.arrange_settings_error_ready(),
                "settings tab is not loaded yet"
            );
        });
        let error = tempest_ui::foundation::read_settings(directory.path()).unwrap_err();
        assert_eq!(error.file, "settings.json");
        assert!(error.message.contains("editor.fontSize"));
        cx.run_until_parked();
        assert!(view.read_with(cx, |view, _| view.arrange_settings_error_ready()));
        let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
        assert!(visual.debug_bounds("config-error").is_some());
        assert!(visual.debug_bounds("config-error-message").is_some());
        assert!(visual.debug_bounds("caret-position").is_some());
    }

    #[test]
    fn every_main_derived_scene_uses_real_definition_tabs_except_the_unanswered_trust_dialog() {
        for name in [
            "main",
            "dialog-quit",
            "dialog-conflict",
            "dialog-dirty-close",
            "project-hidden",
            "menu-context-tree",
            "menu-context-editor",
            "menu-context-tab",
            "menu-project",
            "tooltip-disabled",
            "palette",
            "quick-open",
            "recent-files",
            "go-to-line",
            "switcher",
        ] {
            let scene = tempest_ui::state::scenes::find(name).unwrap();
            assert!(features_main(scene), "{name} still uses the spine-only tab");
        }
        for name in ["dialog-trust", "shell", "status-not-found"] {
            assert!(!features_main(
                tempest_ui::state::scenes::find(name).unwrap()
            ));
        }
    }
    #[test]
    fn main_scene_overlays_are_deferred_until_the_real_definition_has_completed() {
        use tempest_ui::state::scenes::Step;
        for step in [
            Step::Quit,
            Step::SaveConflict,
            Step::DirtyClose,
            Step::TreeMenu,
            Step::EditorMenu,
            Step::TabMenu,
            Step::ProjectMenu,
            Step::HoverRun,
            Step::ToggleProject,
            Step::Palette,
            Step::QuickOpen,
            Step::RecentFiles,
            Step::GoToLine,
            Step::Switcher,
            Step::About,
        ] {
            assert!(
                !base_step(&step),
                "{step:?} blocks the definition action too early"
            );
        }
        for step in [Step::MainDocuments, Step::MainTree, Step::FocusEditor] {
            assert!(base_step(&step));
        }
    }

    #[test]
    fn debugger_surfaces_use_the_driver_fixture() {
        use tempest_ui::state::scenes::{DebugScene, find};

        for (name, kind) in [
            ("debug-window-paused", DebugScene::WindowPaused),
            ("debug-console", DebugScene::Console),
            ("debug-window-empty", DebugScene::WindowEmpty),
            ("debug-paused-line", DebugScene::PausedLine),
            ("debug-variables", DebugScene::Variables),
            ("debug-watches", DebugScene::Watches),
            ("debug-watch-telex", DebugScene::WatchTelex),
            ("debug-evaluate", DebugScene::Evaluate),
            ("debug-evaluate-telex", DebugScene::EvaluateTelex),
            ("debug-quick-evaluate", DebugScene::QuickEvaluate),
            ("debug-hover-value", DebugScene::HoverValue),
        ] {
            let scene = find(name).unwrap();
            assert_eq!(scene.steps, &[Step::ShowShell, Step::Debug(kind)]);
            let (_temporary, root) = crate::debug_fixture::build(kind).unwrap();
            assert!(
                std::fs::read_to_string(root.join("server.js"))
                    .unwrap()
                    .contains("function start()"),
                "{name}"
            );
        }
    }

    #[test]
    fn test_gutter_surfaces_use_the_driver_fixture() {
        use tempest_ui::{
            state::scenes::{TestScene, find},
            test_scenes::{GUTTER_FILE, GUTTER_SOURCE},
        };

        for (name, kind) in [
            ("tests-gutter-icons", TestScene::GutterIcons),
            ("tests-gutter-menu", TestScene::GutterMenu),
        ] {
            let scene = find(name).unwrap();
            assert_eq!(scene.steps, &[Step::ShowShell, Step::Tests(kind)]);
            let (_temporary, root) = test_gutter_fixture().unwrap();
            assert_eq!(
                std::fs::read_to_string(root.join(GUTTER_FILE)).unwrap(),
                GUTTER_SOURCE
            );
        }
    }

    #[test]
    fn test_window_surfaces_use_the_driver_fixture() {
        use tempest_ui::{
            state::scenes::{TestScene, find},
            test_scenes::{RESULTS_FILE, RESULTS_SOURCE},
        };

        let (_temporary, root) = test_gutter_fixture().unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join(RESULTS_FILE)).unwrap(),
            RESULTS_SOURCE
        );
        for (name, kind) in [
            ("tests-window-results", TestScene::WindowResults),
            ("tests-window-failed-output", TestScene::WindowFailedOutput),
            ("tests-window-empty", TestScene::WindowEmpty),
            ("tests-window-search-telex", TestScene::WindowSearchTelex),
        ] {
            assert_eq!(
                find(name).unwrap().steps,
                &[Step::ShowShell, Step::Tests(kind)]
            );
        }
    }

    #[test]
    fn test_subject_chooser_uses_the_driver_fixture() {
        use tempest_ui::{
            state::{
                scenes::{TestScene, find},
                test_subject::counterparts,
            },
            test_scenes::{RESULTS_FILE, SUBJECT_FILE, SUBJECT_SPEC_FILE},
        };

        assert_eq!(
            find("tests-subject-chooser").unwrap().steps,
            &[Step::ShowShell, Step::Tests(TestScene::SubjectChooser)]
        );
        let (_temporary, root) = test_gutter_fixture().unwrap();
        test_subject_fixture(&root).unwrap();
        assert_eq!(
            counterparts(&root, &root.join(SUBJECT_FILE), |candidate| {
                candidate.canonicalize().ok().filter(|path| path.is_file())
            }),
            [root.join(RESULTS_FILE), root.join(SUBJECT_SPEC_FILE)]
        );
    }

    #[test]
    fn single_test_debug_surfaces_use_temporary_fixtures() {
        use tempest_ui::{
            state::scenes::{DebugScene, TestScene, find},
            test_scenes::{DEBUG_TEST_FILE, DEBUG_TEST_SOURCE, prepare_test_debug_menu_fixture},
        };

        assert_eq!(
            find("tests-gutter-menu-debug").unwrap().steps,
            &[Step::ShowShell, Step::Tests(TestScene::GutterMenuDebug)]
        );
        let (_temporary, root) = test_gutter_fixture().unwrap();
        prepare_test_debug_menu_fixture(&root).unwrap();
        assert!(root.join("node_modules/jest/cli.js").is_file());

        let paused = DebugScene::TestPaused;
        assert_eq!(
            find("debug-test-paused").unwrap().steps,
            &[Step::ShowShell, Step::Debug(paused)]
        );
        let (_temporary, root) = crate::debug_fixture::build(paused).unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join(DEBUG_TEST_FILE)).unwrap(),
            DEBUG_TEST_SOURCE
        );
    }

    fn open_chrome_test_window(
        cx: &mut gpui::TestAppContext,
        root: Option<&std::path::Path>,
        directory: &std::path::Path,
        size: gpui::Size<gpui::Pixels>,
    ) -> gpui::WindowHandle<Foundation> {
        use tempest_ui::{project_switch, state::theme::Appearance, theme_adapter};

        cx.executor().allow_parking();
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(theme_adapter::ThemeAdapter::new(Appearance::Dark));
            theme_adapter::register_fonts(app);
            project_switch::install_for_launch(directory.into(), root, |_| {}, app);
            app.open_window(
                gpui::WindowOptions {
                    window_bounds: Some(gpui::WindowBounds::Windowed(gpui::Bounds::new(
                        gpui::Point::default(),
                        size,
                    ))),
                    ..Default::default()
                },
                |window, app| match root {
                    Some(root) => project_switch::build_root(
                        window,
                        app,
                        root.into(),
                        None,
                        directory.into(),
                        Ok(Default::default()),
                    ),
                    None => project_switch::build_welcome_root(
                        window,
                        app,
                        directory.into(),
                        Ok(Default::default()),
                    ),
                },
            )
            .unwrap()
        })
    }

    fn wait_for_chrome_scene(
        kind: ChromeScene,
        window: gpui::WindowHandle<Foundation>,
        cx: &mut gpui::TestAppContext,
    ) -> gpui::VisualTestContext {
        let view = window.root(cx).unwrap();
        let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            visual.run_until_parked();
            let ready = visual.update(|window, app| {
                view.update(app, |view, cx| advance_chrome_scene(kind, view, window, cx))
            });
            if ready {
                visual.run_until_parked();
                return visual;
            }
            assert!(Instant::now() < deadline, "{kind:?} did not become ready");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[gpui::test]
    fn package_manager_scenes_use_the_driver_fixture(cx: &mut gpui::TestAppContext) {
        for (name, selectors) in [
            (
                "npm-scripts-managers",
                &["npm-manager-0", "npm-manager-2", "npm-manager-4"][..],
            ),
            (
                "run-config-manager",
                &["run-dialog-command-preview", "run-dialog-choice-1"][..],
            ),
        ] {
            let kind = chrome_kind(tempest_ui::state::scenes::find(name).unwrap()).unwrap();
            let (temporary, root) = chrome_fixture(kind).unwrap().unwrap();
            let support = tempfile::tempdir().unwrap();
            cx.update(|app| keep_chrome_fixture(temporary, app));
            let window = open_chrome_test_window(
                cx,
                Some(&root),
                support.path(),
                tempest_ui::theme_adapter::capture_size(),
            );
            let mut visual = wait_for_chrome_scene(kind, window, cx);
            for selector in selectors {
                assert!(
                    visual.debug_bounds(selector).is_some(),
                    "missing {selector}"
                );
            }
            assert!(root.join("packages/design/package.json").is_file());
        }
    }

    #[gpui::test]
    fn the_package_manager_fixture_outlives_the_ready_line(cx: &mut gpui::TestAppContext) {
        let (temporary, root) = package_manager_fixture().unwrap();
        cx.update(|app| keep_chrome_fixture(temporary, app));
        cx.run_until_parked();
        assert!(root.join(".tempest/run.json").is_file());
    }

    #[gpui::test]
    fn header_scenes_wait_for_the_branch_and_the_selected_configuration(
        cx: &mut gpui::TestAppContext,
    ) {
        use tempest_ui::chrome_scenes::{scene_capture_size, seed_chrome_recents};

        for (name, selector) in [
            ("header-widgets", "toolbar-vcs"),
            ("header-narrow", "toolbar-overflow"),
            ("header-overflow-menu", "menu-row-0-0"),
            ("header-project-menu", "menu-annotation-0-0"),
        ] {
            let kind = chrome_kind(tempest_ui::state::scenes::find(name).unwrap()).unwrap();
            let (temporary, root) = chrome_fixture(kind).unwrap().unwrap();
            let support = tempfile::tempdir().unwrap();
            if kind == ChromeScene::HeaderProjectMenu {
                seed_chrome_recents(support.path()).unwrap();
            }
            cx.update(|app| keep_chrome_fixture(temporary, app));
            let window =
                open_chrome_test_window(cx, Some(&root), support.path(), scene_capture_size(name));
            let mut visual = wait_for_chrome_scene(kind, window, cx);
            assert!(
                visual.debug_bounds(selector).is_some(),
                "{name}: missing {selector}"
            );
            assert!(
                root.join(".git/HEAD").is_file(),
                "{name}: fixture at readiness"
            );
        }
    }

    #[gpui::test]
    fn the_header_running_scene_does_not_show_the_run_tab(cx: &mut gpui::TestAppContext) {
        let kind = ChromeScene::HeaderRunning;
        let (temporary, root) = chrome_fixture(kind).unwrap().unwrap();
        let support = tempfile::tempdir().unwrap();
        cx.update(|app| keep_chrome_fixture(temporary, app));
        let window = open_chrome_test_window(
            cx,
            Some(&root),
            support.path(),
            tempest_ui::theme_adapter::capture_size(),
        );
        let mut visual = wait_for_chrome_scene(kind, window, cx);
        assert!(visual.debug_bounds("toolbar-stop").is_some());
        assert!(visual.debug_bounds("dock-tab-run").is_none());
    }

    #[gpui::test]
    fn welcome_scenes_skip_the_trust_gate_and_need_no_root(cx: &mut gpui::TestAppContext) {
        for (name, list, search_result) in [
            ("welcome", "welcome-projects", None),
            ("welcome-search", "welcome-projects", Some("welcome-row-1")),
            ("welcome-empty", "welcome-empty", None),
        ] {
            let kind = chrome_kind(tempest_ui::state::scenes::find(name).unwrap()).unwrap();
            assert!(chrome_fixture(kind).unwrap().is_none());
            let support = tempfile::tempdir().unwrap();
            if kind != ChromeScene::WelcomeEmpty {
                tempest_ui::chrome_scenes::seed_chrome_recents(support.path()).unwrap();
            }
            let window = open_chrome_test_window(
                cx,
                None,
                support.path(),
                tempest_ui::theme_adapter::capture_size(),
            );
            let view = window.root(cx).unwrap();
            let mut visual = wait_for_chrome_scene(kind, window, cx);
            assert!(visual.debug_bounds(list).is_some(), "{name} missing {list}");
            assert!(visual.debug_bounds("stripe").is_none());
            assert!(visual.debug_bounds("stripe-right").is_none());
            if let Some(result) = search_result {
                assert!(visual.debug_bounds(result).is_some());
                assert!(visual.debug_bounds("welcome-row-2").is_none());
            }
            assert_eq!(view.read_with(cx, |view, _| view.server_trust()), None);
            assert!(!support.path().join("layout").exists());
        }
    }

    #[gpui::test]
    fn docking_scenes_wait_for_the_arranged_layout(cx: &mut gpui::TestAppContext) {
        for (name, selectors) in [
            (
                "docks-three-sides",
                &["dock-left", "dock-right", "dock", "dock-tab-terminal"][..],
            ),
            ("stripe-move-menu", &["menu-row-0-0", "menu-row-0-1"][..]),
            ("dock-maximized", &["dock", "dock-maximize"][..]),
        ] {
            let kind = chrome_kind(tempest_ui::state::scenes::find(name).unwrap()).unwrap();
            let (temporary, root) = chrome_fixture(kind).unwrap().unwrap();
            let support = tempfile::tempdir().unwrap();
            cx.update(|app| keep_chrome_fixture(temporary, app));
            let window = open_chrome_test_window(
                cx,
                Some(&root),
                support.path(),
                tempest_ui::theme_adapter::capture_size(),
            );
            let mut visual = wait_for_chrome_scene(kind, window, cx);
            for selector in selectors {
                assert!(
                    visual.debug_bounds(selector).is_some(),
                    "{name}: missing {selector}"
                );
            }
            if kind == ChromeScene::DockMaximized {
                let dock = visual.debug_bounds("dock").unwrap();
                assert!(dock.size.height > tempest_ui::theme_adapter::length(800.));
            }
        }
    }

    #[gpui::test]
    fn docking_scenes_do_not_read_or_write_the_users_layout(cx: &mut gpui::TestAppContext) {
        let (temporary, root) = chrome_fixture(ChromeScene::DocksThreeSides)
            .unwrap()
            .unwrap();
        let support = tempfile::tempdir().unwrap();
        let user_support = tempfile::tempdir().unwrap();
        let user_layout = user_support.path().join("layout/v1/layout.json");
        fs::create_dir_all(user_layout.parent().unwrap()).unwrap();
        fs::write(&user_layout, "user layout").unwrap();
        cx.update(|app| keep_chrome_fixture(temporary, app));
        let window = open_chrome_test_window(
            cx,
            Some(&root),
            support.path(),
            tempest_ui::theme_adapter::capture_size(),
        );
        let visual = wait_for_chrome_scene(ChromeScene::DocksThreeSides, window, cx);
        visual.executor().advance_clock(Duration::from_millis(201));
        visual.run_until_parked();
        assert_eq!(
            fs::read_dir(support.path().join("layout/v1"))
                .unwrap()
                .count(),
            1
        );
        assert_eq!(fs::read_to_string(user_layout).unwrap(), "user layout");
    }

    #[gpui::test]
    fn chrome_scenes_stop_redrawing_once_ready(cx: &mut gpui::TestAppContext) {
        use std::{cell::Cell, rc::Rc};
        use tempest_ui::chrome_scenes::{scene_capture_size, seed_chrome_recents};

        for name in [
            "npm-scripts-managers",
            "run-config-manager",
            "header-widgets",
            "header-narrow",
            "header-overflow-menu",
            "header-project-menu",
            "header-running",
            "welcome",
            "welcome-search",
            "welcome-empty",
            "docks-three-sides",
            "stripe-move-menu",
            "dock-maximized",
        ] {
            let kind = chrome_kind(tempest_ui::state::scenes::find(name).unwrap()).unwrap();
            let fixture = chrome_fixture(kind).unwrap();
            let support = tempfile::tempdir().unwrap();
            if matches!(name, "welcome" | "welcome-search" | "header-project-menu") {
                seed_chrome_recents(support.path()).unwrap();
            }
            let root = fixture.as_ref().map(|(_, root)| root.clone());
            if let Some((temporary, _)) = fixture {
                cx.update(|app| keep_chrome_fixture(temporary, app));
            }
            let window = open_chrome_test_window(
                cx,
                root.as_deref(),
                support.path(),
                scene_capture_size(name),
            );
            let view = window.root(cx).unwrap();
            let mut visual = wait_for_chrome_scene(kind, window, cx);
            let notified = Rc::new(Cell::new(0));
            let counter = notified.clone();
            visual.update(|_, app| {
                app.observe(&view, move |_, _| counter.set(counter.get() + 1))
                    .detach()
            });
            let mut frames = 0;
            for _ in 0..30 {
                visual.executor().advance_clock(Duration::from_millis(100));
                visual.run_until_parked();
                frames += visual.update(|window, app| window.simulate_next_frame(app));
                visual.run_until_parked();
            }
            assert_eq!(
                (notified.get(), frames),
                (0, 0),
                "{name}: (notifications, frame callbacks) after ready"
            );
        }
    }

    #[gpui::test]
    fn refactor_scenes_on_the_project_tree_reach_the_drivers_readiness(
        cx: &mut gpui::TestAppContext,
    ) {
        use tempest_ui::state::scenes::{Step, find};
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/ts-sample")
            .canonicalize()
            .unwrap();
        let mut stuck = Vec::new();
        for name in [
            "intentions-popup-eslint",
            "intentions-popup-eslint-loading",
            "refactor-preview",
            "refactor-preview-conflicts",
            "refactor-preview-stale",
            "tree-move-dialog",
            "tree-move-dialog-telex",
            "tree-move-error",
            "tree-copy-dialog",
            "refactor-this-move",
            "refactor-preview-move",
        ] {
            let scene = find(name).unwrap();
            let kind = scene
                .steps
                .iter()
                .find_map(|step| match step {
                    Step::Refactor(kind) => Some(*kind),
                    _ => None,
                })
                .unwrap();
            let support = tempfile::tempdir().unwrap();
            let window = open_chrome_test_window(
                cx,
                Some(&root),
                support.path(),
                tempest_ui::theme_adapter::capture_size(),
            );
            let view = window.root(cx).unwrap();
            let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut steps_arranged = false;
            loop {
                visual.executor().advance_clock(Duration::from_millis(10));
                visual.run_until_parked();
                // The same order as the driver: answer trust, run the steps, then arrange.
                if !steps_arranged {
                    steps_arranged = visual.update(|window, app| {
                        view.update(app, |view, cx| {
                            if view.trust_dialog_visible() {
                                view.answer_folder_trust(features_main(scene), cx);
                            }
                            if view.server_trust().is_none() {
                                return false;
                            }
                            arrange(scene, false, view, window, cx);
                            view.arrange_refactor_scene(kind, window, cx);
                            true
                        })
                    });
                }
                let state = visual.update(|_, app| {
                    let view = view.read(app);
                    (
                        steps_arranged && view.refactor_scene_ready(kind),
                        view.documents_ready(),
                        view.active_syntax_ready(),
                        !scene.tree_required || view.tree_scene_ready(app),
                    )
                });
                if state == (true, true, true, true) {
                    break;
                }
                if Instant::now() >= deadline {
                    stuck.push(format!("{name}: {state:?}"));
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        assert!(
            stuck.is_empty(),
            "(refactor, documents, syntax, tree) readiness never settled:\n{}",
            stuck.join("\n")
        );
    }

    #[test]
    fn breakpoint_surfaces_use_the_driver_fixture() {
        use tempest_ui::{
            breakpoint_scenes::{KINDS_FILE, KINDS_SOURCE},
            state::scenes::BreakpointScene,
        };
        let scene = tempest_ui::state::scenes::find("gutter-breakpoint-kinds").unwrap();
        let kind = breakpoint_kind(scene).expect("scene driver recognizes the breakpoint step");
        assert_eq!(kind, BreakpointScene::GutterKinds);
        let (_temporary, root) = crate::breakpoint_fixture::build(kind).unwrap();
        let source = std::fs::read_to_string(root.join(KINDS_FILE)).unwrap();
        assert_eq!(source, KINDS_SOURCE);
        assert!(source.lines().count() >= 9);
    }
    #[test]
    fn json_surfaces_use_the_driver_fixture() {
        use tempest_ui::{json_scenes::fixture, state::scenes::JsonScene};
        for (name, expected) in [
            ("json-diagnostics", JsonScene::Diagnostics),
            ("json-strict-comment", JsonScene::StrictComment),
            ("jsonc-comments", JsonScene::JsoncComments),
            ("json5-highlight", JsonScene::Json5Highlight),
            ("json-schema-offline", JsonScene::Offline),
        ] {
            let scene = tempest_ui::state::scenes::find(name).unwrap();
            let kind = json_kind(scene).unwrap();
            assert_eq!(kind, expected);
            let (file, source) = fixture(kind);
            let (_temp, root) = crate::json_fixture::build(kind).unwrap();
            assert_eq!(std::fs::read_to_string(root.join(file)).unwrap(), source);
        }
    }

    #[test]
    fn console_scenes_build_their_fixture_and_steps() {
        use tempest_ui::state::scenes::find;

        for name in [
            "debug-console-repl",
            "debug-console-multiline",
            "debug-console-telex",
            "debug-console-completion",
            "debug-console-running",
        ] {
            let scene = find(name).expect(name);
            let [Step::ShowShell, Step::Debug(kind)] = scene.steps else {
                panic!("{name} should drive the Debug scene directly");
            };
            let (temporary, root) = crate::debug_fixture::build(*kind).unwrap();
            let source = root.join("server.js");
            assert!(
                std::fs::read_to_string(&source)
                    .unwrap()
                    .contains("const config = { host: 'localhost', retries: 3 }"),
                "{name}"
            );
            drop(temporary);
            assert!(!source.exists(), "{name} fixture should own its root");
        }
    }

    #[test]
    fn attach_scenes_build_their_fixture_and_steps() {
        for name in [
            "debug-attach-picker",
            "debug-attach-picker-telex",
            "debug-attach-picker-empty",
            "debug-attached",
        ] {
            let scene = tempest_ui::state::scenes::find(name).expect(name);
            let [Step::ShowShell, Step::Debug(kind)] = scene.steps else {
                panic!("{name} should drive the Debug scene directly");
            };
            let (temporary, root) = crate::debug_fixture::build(*kind).unwrap();
            let source = root.join("server.js");
            assert!(
                std::fs::read_to_string(&source)
                    .unwrap()
                    .contains("function start()"),
                "{name}"
            );
            drop(temporary);
            assert!(!source.exists(), "{name} fixture should own its root");
        }
    }

    #[test]
    fn terminal_debugger_offer_drives_a_trusted_workbench_step() {
        let scene = tempest_ui::state::scenes::find("terminal-debugger-offer")
            .expect("terminal debugger offer scene");
        let [Step::ShowShell, Step::MainTree, step] = scene.steps else {
            panic!("terminal debugger offer must open the Project tree before the dock");
        };
        assert_eq!(workbench_step(scene), Some(*step));
        assert!(workbench_trusted(*step));
    }

    #[test]
    fn navigation_scenes_use_the_main_fixture() {
        use tempest_ui::{
            nav_scenes,
            state::scenes::{NavScene, SCENES},
        };
        let root =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ts-sample");
        let mut navigation = Vec::new();
        for scene in SCENES {
            if let Some(kind) = nav_kind(scene) {
                assert!(scene.tree_required, "{}", scene.name);
                assert!(scene.steps.contains(&Step::MainTree), "{}", scene.name);
                assert!(
                    root.join(nav_scenes::fixture(kind)).is_file(),
                    "{}",
                    scene.name
                );
                navigation.push(kind);
            }
        }
        for kind in [
            NavScene::Structure,
            NavScene::StructureEmpty,
            NavScene::StructureNoServer,
        ] {
            assert!(navigation.contains(&kind), "{kind:?}");
        }
        assert!(root.join(nav_scenes::CALLERS_FILE).is_file());
    }

    #[gpui::test]
    fn insight_scenes_use_the_project_tree_and_the_driver_hook(cx: &mut gpui::TestAppContext) {
        use tempest_ui::{
            state::{scenes::InsightScene, theme::Appearance},
            theme_adapter,
        };

        let scene = Scene {
            name: "insight-readiness",
            tree_required: true,
            tooltip_required: false,
            steps: &[
                Step::ShowShell,
                Step::MainTree,
                Step::Insight(InsightScene::TypeInfo),
            ],
        };
        assert_eq!(insight_kind(&scene), Some(InsightScene::TypeInfo));
        assert!(scene.steps.contains(&Step::MainTree));

        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_global(theme_adapter::ThemeAdapter::new(Appearance::Dark));
            theme_adapter::register_fonts(cx);
        });
        let window = cx.add_window(Foundation::new);
        window
            .update(cx, |view, window, cx| {
                let kind = insight_kind(&scene).unwrap();
                view.arrange_insight_scene(kind, window, cx);
                assert!(!view.insight_scene_ready(kind));
            })
            .unwrap();
    }

    #[test]
    fn view_scenes_use_the_main_fixture() {
        use tempest_ui::{
            state::scenes::{SCENES, ViewScene},
            view_scenes,
        };
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/ts-sample")
            .canonicalize()
            .unwrap();
        let mut kinds = Vec::new();
        for scene in SCENES {
            let Some(kind) = view_kind(scene) else {
                continue;
            };
            let path = root.join(view_scenes::fixture(kind));
            assert!(path.is_file(), "{}: {}", scene.name, path.display());
            assert!(
                path.canonicalize().unwrap().starts_with(&root),
                "{}",
                scene.name
            );
            assert!(
                !features_main(scene),
                "{} should use an untrusted folder",
                scene.name
            );
            kinds.push(kind);
        }
        assert!(kinds.contains(&ViewScene::RegionsFolded));
        assert!(kinds.contains(&ViewScene::RegionsUnfolded));
        assert!(kinds.contains(&ViewScene::IndentGuides));
        assert!(kinds.contains(&ViewScene::SplitRight));
        assert!(kinds.contains(&ViewScene::SplitDown));
        assert!(kinds.contains(&ViewScene::ColumnBlock));
        assert!(kinds.contains(&ViewScene::ColumnBlockTelex));
        assert!(kinds.contains(&ViewScene::SoftWrap));
        assert!(kinds.contains(&ViewScene::SoftWrapMarkdown));
        assert!(kinds.contains(&ViewScene::StickyLines));
    }

    #[test]
    fn the_driver_reads_the_history_run_kind_from_the_scene_steps() {
        use tempest_ui::state::{history_run_scenes::HistoryRunScene, scenes::find};
        assert_eq!(
            history_run_kind(find("history-file").unwrap()),
            Some(HistoryRunScene::File)
        );
        assert_eq!(
            history_run_kind(find("history-empty").unwrap()),
            Some(HistoryRunScene::Empty)
        );
        assert_eq!(history_run_kind(find("shell").unwrap()), None);
    }

    #[test]
    fn the_driver_dispatches_the_folder_history_scene() {
        use tempest_ui::state::{history_run_scenes::HistoryRunScene, scenes::find};
        assert_eq!(
            history_run_kind(find("history-folder").unwrap()),
            Some(HistoryRunScene::Folder)
        );
    }

    #[test]
    fn the_driver_dispatches_the_selection_history_scene() {
        use tempest_ui::state::{history_run_scenes::HistoryRunScene, scenes::find};
        assert_eq!(
            history_run_kind(find("history-selection").unwrap()),
            Some(HistoryRunScene::Selection)
        );
    }

    #[test]
    fn the_driver_dispatches_the_put_label_scene() {
        use tempest_ui::state::{history_run_scenes::HistoryRunScene, scenes::find};
        assert_eq!(
            history_run_kind(find("history-put-label").unwrap()),
            Some(HistoryRunScene::PutLabel)
        );
    }

    #[test]
    fn the_driver_dispatches_both_recent_changes_scenes() {
        use tempest_ui::state::{history_run_scenes::HistoryRunScene, scenes::find};

        for (name, kind) in [
            ("recent-changes", HistoryRunScene::RecentChanges),
            (
                "recent-changes-filtered",
                HistoryRunScene::RecentChangesFiltered,
            ),
        ] {
            assert_eq!(history_run_kind(find(name).unwrap()), Some(kind));
        }
    }

    #[test]
    fn the_driver_dispatches_the_history_filter_scene() {
        use tempest_ui::state::{history_run_scenes::HistoryRunScene, scenes::find};
        assert_eq!(
            history_run_kind(find("history-filter").unwrap()),
            Some(HistoryRunScene::Filter)
        );
    }

    #[test]
    fn the_driver_dispatches_both_typescript_run_scenes() {
        use tempest_ui::state::{history_run_scenes::HistoryRunScene, scenes::find};

        for (name, kind) in [
            ("run-ts-node", HistoryRunScene::RunTsNode),
            ("run-ts-tsx", HistoryRunScene::RunTsTsx),
        ] {
            assert_eq!(history_run_kind(find(name).unwrap()), Some(kind));
        }
    }

    #[test]
    fn the_driver_reads_the_compile_problems_kind_from_the_scene_steps() {
        use tempest_ui::state::{history_run_scenes::HistoryRunScene, scenes::find};
        assert_eq!(
            history_run_kind(find("compile-ts-problems").unwrap()),
            Some(HistoryRunScene::CompileTsProblems)
        );
    }

    #[test]
    fn the_driver_dispatches_both_tsconfig_chooser_scenes() {
        use tempest_ui::state::{history_run_scenes::HistoryRunScene, scenes::find};

        for (name, kind) in [
            ("tsconfig-chooser", HistoryRunScene::TsconfigChooser),
            (
                "tsconfig-chooser-telex",
                HistoryRunScene::TsconfigChooserTelex,
            ),
        ] {
            assert_eq!(history_run_kind(find(name).unwrap()), Some(kind));
        }
    }

    #[test]
    fn the_driver_dispatches_both_install_notice_scenes_with_trust() {
        use tempest_ui::state::{history_run_scenes::HistoryRunScene, scenes::find};

        for (name, kind) in [
            ("install-notice", HistoryRunScene::InstallNotice),
            (
                "install-notice-right-dock",
                HistoryRunScene::InstallNoticeRightDock,
            ),
        ] {
            assert_eq!(history_run_kind(find(name).unwrap()), Some(kind));
            assert!(install_notice_scene(Some(kind)));
        }
        assert!(!install_notice_scene(Some(HistoryRunScene::File)));
        assert!(!install_notice_scene(None));
    }

    fn tree_snapshot(
        root: &std::path::Path,
    ) -> Vec<(PathBuf, Option<Vec<u8>>, u64, std::time::SystemTime, u32)> {
        use std::os::unix::fs::PermissionsExt;
        let mut entries = Vec::new();
        let mut pending = vec![root.to_owned()];
        while let Some(path) = pending.pop() {
            let metadata = fs::symlink_metadata(&path).unwrap();
            if metadata.is_dir() {
                pending.extend(
                    fs::read_dir(&path)
                        .unwrap()
                        .map(|entry| entry.unwrap().path()),
                );
            }
            entries.push((
                path.clone(),
                metadata.is_file().then(|| fs::read(&path).unwrap()),
                metadata.len(),
                metadata.modified().unwrap(),
                metadata.permissions().mode(),
            ));
        }
        entries.sort();
        entries
    }

    fn caller_install_project(parent: &std::path::Path) -> PathBuf {
        let project = parent.join("project");
        let marker = project.join("node_modules/.package-lock.json");
        fs::create_dir_all(marker.parent().unwrap()).unwrap();
        fs::create_dir_all(project.join("src/session")).unwrap();
        fs::write(
            project.join("package.json"),
            r#"{"name":"caller","scripts":{"check":"eslint ."}}"#,
        )
        .unwrap();
        fs::write(project.join("package-lock.json"), "{}").unwrap();
        fs::write(&marker, "{}").unwrap();
        fs::write(project.join("src/session/store.ts"), "export {};\n").unwrap();
        project
    }

    #[test]
    fn install_scene_preparation_leaves_the_supplied_project_untouched() {
        use tempest_ui::{
            history_run_scenes::prepare_history_run_scene,
            state::history_run_scenes::HistoryRunScene,
        };

        let temp = tempfile::tempdir().unwrap();
        let parent = temp.path().canonicalize().unwrap();
        let project = caller_install_project(&parent);
        // The file-history scenes seed revisions from this line.
        fs::write(
            project.join("src/session/store.ts"),
            "const DEFAULT_RETRIES = 3;\n",
        )
        .unwrap();
        let support = parent.join("support");
        let before = tree_snapshot(&project);
        for kind in [
            HistoryRunScene::InstallNotice,
            HistoryRunScene::InstallNoticeRightDock,
            HistoryRunScene::File,
            HistoryRunScene::Empty,
            HistoryRunScene::Folder,
            HistoryRunScene::Selection,
            HistoryRunScene::PutLabel,
            HistoryRunScene::RecentChanges,
            HistoryRunScene::RecentChangesFiltered,
            HistoryRunScene::Filter,
            HistoryRunScene::RunTsNode,
            HistoryRunScene::RunTsTsx,
            HistoryRunScene::CompileTsProblems,
            HistoryRunScene::TsconfigChooser,
            HistoryRunScene::TsconfigChooserTelex,
        ] {
            prepare_history_run_scene(kind, &project, &support).unwrap();
            assert_eq!(tree_snapshot(&project), before);
        }
    }

    #[test]
    fn run_scenes_add_their_files_to_a_copy_they_own() {
        use tempest_ui::state::history_run_scenes::HistoryRunScene;

        let temp = tempfile::tempdir().unwrap();
        let project = caller_install_project(&temp.path().canonicalize().unwrap());
        let before = tree_snapshot(&project);
        for (kind, files) in [
            (HistoryRunScene::RunTsNode, &["src/main.ts"][..]),
            (HistoryRunScene::RunTsTsx, &["src/main.ts"]),
            (
                HistoryRunScene::TsconfigChooser,
                &[
                    "tsconfig.build.json",
                    "tsconfig.json",
                    "packages/api/tsconfig.json",
                ],
            ),
            (
                HistoryRunScene::TsconfigChooserTelex,
                &[
                    "tsconfig.build.json",
                    "tsconfig.json",
                    "packages/api/tsconfig.json",
                ],
            ),
        ] {
            assert!(tempest_ui::history_run_scenes::run_scene_adds_files(kind));
            let (temporary, root) = run_scene_fixture(kind, &project).unwrap();
            assert_eq!(tree_snapshot(&project), before);
            assert!(root.starts_with(temporary.path().canonicalize().unwrap()));
            assert_eq!(root.file_name(), project.file_name());
            assert!(root.join("src/session/store.ts").is_file());
            for file in files {
                assert!(root.join(file).is_file(), "{kind:?} needs {file}");
            }
        }
        assert!(!tempest_ui::history_run_scenes::run_scene_adds_files(
            HistoryRunScene::File
        ));
    }

    #[test]
    fn the_install_scene_prepares_a_stale_copy_it_owns() {
        let temp = tempfile::tempdir().unwrap();
        let project = caller_install_project(&temp.path().canonicalize().unwrap());
        let before = tree_snapshot(&project);
        let (temporary, root) = install_scene_fixture(&project).unwrap();
        assert_eq!(tree_snapshot(&project), before);
        assert!(root.starts_with(temporary.path().canonicalize().unwrap()));
        assert_eq!(root.file_name(), project.file_name());
        let modified = |path: &str| fs::metadata(root.join(path)).unwrap().modified().unwrap();
        assert_eq!(
            modified("node_modules/.package-lock.json"),
            std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1)
        );
        assert!(modified("package.json") > modified("package-lock.json"));
        let manifest = fs::read_to_string(root.join("package.json")).unwrap();
        assert!(
            manifest.contains(r#""check": "tsc --noEmit""#),
            "{manifest}"
        );
        assert_eq!(
            fs::read(root.join("src/session/store.ts")).unwrap(),
            fs::read(project.join("src/session/store.ts")).unwrap()
        );
        drop(temporary);
        assert!(!root.exists());
    }

    #[test]
    fn dialog_about_scene_requires_a_frame_submitted_after_the_overlay_appears() {
        let mut visible_at = None;
        let stale = Instant::now() - Duration::from_secs(1);
        assert!(!about_frame_ready(
            false,
            &mut visible_at,
            Some(stale),
            || {
                panic!("the overlay is still hidden");
            }
        ));
        assert!(!about_frame_ready(
            true,
            &mut visible_at,
            Some(stale),
            || {}
        ));
        let fresh = visible_at.unwrap();
        assert!(about_frame_ready(
            true,
            &mut visible_at,
            Some(fresh),
            || {
                panic!("the overlay already requested a frame");
            }
        ));
    }

    #[gpui::test]
    fn dialog_about_scene_is_ready_when_the_branded_overlay_is_visible_offline(
        cx: &mut gpui::TestAppContext,
    ) {
        use std::os::unix::fs::PermissionsExt;

        let scene = tempest_ui::state::scenes::find("dialog-about").unwrap();
        let support = tempfile::tempdir().unwrap();
        let tools = support.path().join("tools");
        let typescript = tools.join("node_modules/typescript/lib");
        fs::create_dir_all(&typescript).unwrap();
        fs::write(typescript.join("tsserver.js"), "").unwrap();
        for name in ["node", "typescript-language-server"] {
            let executable = tools.join(name);
            fs::write(&executable, "#!/bin/sh\nexit 1\n").unwrap();
            fs::set_permissions(executable, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/ts-sample")
            .canonicalize()
            .unwrap();
        let window = open_chrome_test_window(
            cx,
            Some(&root),
            support.path(),
            tempest_ui::theme_adapter::capture_size(),
        );
        let view = window.root(cx).unwrap();
        let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        visual.update(|window, app| {
            view.update(app, |view, cx| {
                view.set_scene_language_server_path(tools.into_os_string());
                view.set_scene_language_server_path(Default::default());
                if view.trust_dialog_visible() {
                    view.answer_folder_trust(false, cx);
                }
                assert!(features_main(scene));
                arrange(scene, false, view, window, cx);
                assert!(!view.about_dialog_visible());
                // The live driver's definition readiness controls when it calls this pass.
                arrange(scene, true, view, window, cx);
                assert!(view.about_dialog_visible());
            })
        });
        visual.run_until_parked();
        let panel = visual.debug_bounds("modal-panel").unwrap();
        let glyph = visual.debug_bounds("dialog-glyph").unwrap();
        assert!(panel.contains(&glyph.center()));

        let deadline = Instant::now() + Duration::from_secs(3);
        while !visual.update(|_, app| view.read(app).language_server_not_found()) {
            assert!(
                Instant::now() < deadline,
                "host language server discovery was not disabled"
            );
            std::thread::sleep(Duration::from_millis(10));
            visual.run_until_parked();
        }
    }

    #[test]
    fn assist_scenes_use_the_main_fixture() {
        use tempest_ui::{assist_scenes, state::scenes::SCENES};

        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/ts-sample")
            .canonicalize()
            .unwrap();
        let mut count = 0;
        for (scene, kind) in SCENES
            .iter()
            .filter_map(|scene| Some((scene, assist_kind(scene)?)))
        {
            let path = root.join(assist_scenes::fixture(kind));
            assert!(path.is_file(), "{}: {}", scene.name, path.display());
            assert!(
                path.canonicalize().unwrap().starts_with(&root),
                "{}",
                scene.name
            );
            assert!(
                !features_main(scene),
                "{} needs no language server",
                scene.name
            );
            count += 1;
        }
        assert_eq!(count, 10);
        for name in ["geometry.ts", "usage.ts"] {
            assert!(root.join("src/edit-assist").join(name).is_file(), "{name}");
        }
    }

    #[gpui::test]
    fn analysis_scenes_use_the_project_tree_and_the_driver_hook(cx: &mut gpui::TestAppContext) {
        let scene = tempest_ui::state::scenes::find("highlight-level-menu").unwrap();
        let [Step::ShowShell, Step::MainTree, Step::Analysis(kind)] = *scene.steps else {
            panic!("analysis scene must use the Project tree");
        };
        assert_eq!(analysis_kind(scene), Some(kind));
        assert!(scene.tree_required);

        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/ts-sample")
            .canonicalize()
            .unwrap();
        let (owner, mut visual) = analysis_test_window(root, cx);
        visual.update(|window, cx| {
            owner.update(cx, |view, cx| {
                view.prepare_analysis_scene_driver(analysis_kind(scene), cx);
                assert!(!advance_analysis_scene(kind, view, window, cx));
                assert!(view.open_document_ids().is_empty());
                arrange(scene, false, view, window, cx);
            });
        });
        visual.run_until_parked();
        for _ in 0..4 {
            let ready = visual.update(|window, cx| {
                owner.update(cx, |view, cx| {
                    advance_analysis_scene(kind, view, window, cx)
                })
            });
            if ready {
                return;
            }
            visual.run_until_parked();
            visual.update(|window, cx| window.simulate_next_frame(cx));
            visual.run_until_parked();
        }
        panic!("analysis driver hook did not reach readiness");
    }

    #[gpui::test]
    fn older_scenes_do_not_show_the_highlighting_widget(cx: &mut gpui::TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("script.ts");
        std::fs::write(&path, "export const sample = 1;\n").unwrap();
        let (owner, mut visual) = analysis_test_window(root.path().to_owned(), cx);
        let scene = tempest_ui::state::scenes::find("shell").unwrap();
        assert_eq!(analysis_kind(scene), None);
        visual.update(|_, cx| {
            owner.update(cx, |view, cx| {
                view.prepare_analysis_scene_driver(analysis_kind(scene), cx);
                view.open_document(path, cx);
            });
        });
        visual.run_until_parked();
        assert_eq!(
            owner.read_with(&visual, |view, _| view.highlighting_level()),
            Some(tempest_ui::state::analysis::Level::All)
        );
        assert!(visual.debug_bounds("highlighting-level").is_none());
    }

    fn analysis_test_window(
        root: PathBuf,
        cx: &mut gpui::TestAppContext,
    ) -> (gpui::Entity<Foundation>, gpui::VisualTestContext) {
        use tempest_ui::{state::theme::Appearance, theme_adapter};
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_global(theme_adapter::ThemeAdapter::new(Appearance::Dark));
            theme_adapter::register_fonts(cx);
        });
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.open_project(root, cx);
            view.show_shell(cx);
            view
        });
        let owner = window.root(cx).unwrap();
        (
            owner,
            gpui::VisualTestContext::from_window(window.into(), cx),
        )
    }

    #[gpui::test]
    fn refactor_gen_scenes_use_the_project_tree_and_driver_hook(cx: &mut gpui::TestAppContext) {
        use tempest_ui::state::{refactor_gen_scenes::RefactorGenScene, scenes::SCENES};
        let scenes: Vec<_> = SCENES
            .iter()
            .filter(|scene| refactor_gen_kind(scene).is_some())
            .collect();
        assert_eq!(scenes.len(), 20);
        for scene in &scenes {
            assert!(scene.tree_required);
            assert!(!features_main(scene));
            assert_eq!(
                scene.steps,
                &[
                    Step::ShowShell,
                    Step::MainTree,
                    Step::RefactorGen(refactor_gen_kind(scene).unwrap())
                ]
            );
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/ts-sample")
            .canonicalize()
            .unwrap();
        let scene = tempest_ui::state::scenes::find("surround-popup-ts").unwrap();
        let kind = RefactorGenScene::SurroundPopupTs;
        assert_eq!(refactor_gen_kind(scene), Some(kind));
        let (owner, mut visual) = analysis_test_window(root, cx);
        visual.update(|window, cx| {
            owner.update(cx, |view, cx| {
                view.prepare_refactor_gen_scene_driver(refactor_gen_kind(scene), cx);
                assert!(!advance_refactor_gen_scene(kind, view, window, cx));
                assert!(view.open_document_ids().is_empty());
                arrange(scene, false, view, window, cx);
            });
        });
        visual.run_until_parked();
        for _ in 0..6 {
            if visual.update(|window, cx| {
                owner.update(cx, |view, cx| {
                    advance_refactor_gen_scene(kind, view, window, cx)
                })
            }) {
                assert!(visual.debug_bounds("surround-with-popup").is_some());
                return;
            }
            visual.run_until_parked();
            visual.executor().advance_clock(Duration::from_millis(400));
            visual.update(|window, cx| window.simulate_next_frame(cx));
            visual.run_until_parked();
        }
        panic!("refactor-gen hook did not reach readiness");
    }
    #[gpui::test]
    fn refactor_gen_react_scenes_reach_driver_readiness_on_the_copied_root(
        cx: &mut gpui::TestAppContext,
    ) {
        let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures")
            .canonicalize()
            .unwrap();
        let sample = fixtures.join("react-sample");
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        for folder in ["src", "types"] {
            std::fs::create_dir(root.join(folder)).unwrap();
            for entry in std::fs::read_dir(sample.join(folder)).unwrap() {
                let entry = entry.unwrap();
                std::fs::copy(entry.path(), root.join(folder).join(entry.file_name())).unwrap();
            }
        }
        std::fs::copy(sample.join("tsconfig.json"), root.join("tsconfig.json")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(
            fixtures.join("ts-sample/node_modules"),
            root.join("node_modules"),
        )
        .unwrap();

        for (name, selector) in [
            ("extract-component-dialog", "extract-component-dialog"),
            ("extract-component-telex", "extract-component-dialog"),
            ("react-convert-preview", "refactor-preview"),
            ("react-convert-refused", "dialog-body"),
        ] {
            let scene = tempest_ui::state::scenes::find(name).unwrap();
            let kind = refactor_gen_kind(scene).unwrap();
            assert!(root.join(kind.react_source().unwrap()).is_file(), "{name}");
            let (owner, mut visual) = analysis_test_window(root.clone(), cx);
            let trust = tempfile::tempdir().unwrap();
            visual.update(|_, cx| {
                owner.update(cx, |view, cx| {
                    view.prepare_refactor_gen_scene_driver(Some(kind), cx);
                    view.begin_folder_trust(trust.path().to_owned(), cx);
                });
            });
            visual.run_until_parked();
            visual.update(|window, cx| {
                owner.update(cx, |view, cx| {
                    assert!(view.trust_dialog_visible(), "{name}");
                    view.answer_folder_trust(false, cx);
                    assert_eq!(view.server_trust(), Some(false), "{name}");
                    arrange(scene, false, view, window, cx);
                });
            });
            visual.run_until_parked();
            let mut ready = false;
            for _ in 0..8 {
                ready = visual.update(|window, cx| {
                    owner.update(cx, |view, cx| {
                        advance_refactor_gen_scene(kind, view, window, cx)
                    })
                });
                visual.run_until_parked();
                visual.executor().advance_clock(Duration::from_millis(400));
                visual.update(|window, cx| window.simulate_next_frame(cx));
                visual.run_until_parked();
                if ready {
                    break;
                }
            }
            assert!(ready, "{name}");
            assert!(
                visual.debug_bounds(selector).is_some(),
                "{name}: {selector}"
            );
        }
    }

    #[gpui::test]
    fn web_scenes_use_the_project_tree_and_the_driver_hook(cx: &mut gpui::TestAppContext) {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/web-sample")
            .canonicalize()
            .unwrap();
        let (owner, mut visual) = analysis_test_window(root, cx);
        for name in [
            "web-css-highlight",
            "web-scss-highlight",
            "web-less-highlight",
            "web-html-highlight",
            "web-color-swatches-css",
            "web-color-swatches-ts",
            "web-color-picker",
            "web-color-picker-alpha",
            "web-color-picker-telex",
            "web-html-auto-close",
            "web-html-tag-rename",
        ] {
            let scene = tempest_ui::state::scenes::find(name).unwrap();
            let [Step::ShowShell, Step::MainTree, Step::Web(kind)] = *scene.steps else {
                panic!("{name} must use the Project tree");
            };
            assert!(scene.tree_required);
            assert_eq!(web_kind(scene), Some(kind));

            visual.update(|window, cx| {
                owner.update(cx, |view, cx| {
                    view.prepare_web_scene_driver();
                    assert!(!view.web_scene_ready(kind));
                    arrange(scene, false, view, window, cx);
                });
            });
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                visual.run_until_parked();
                visual.update(|window, cx| {
                    window.refresh();
                    window.draw(cx).clear(cx);
                });
                if visual.update(|window, cx| {
                    owner.update(cx, |view, cx| advance_web_scene(kind, view, window, cx))
                }) {
                    break;
                }
                assert!(Instant::now() < deadline, "{name} did not reach readiness");
            }
        }
    }

    #[gpui::test]
    fn rust_highlight_uses_the_project_tree_and_the_driver_hook(cx: &mut gpui::TestAppContext) {
        use tempest_ui::state::{rust_scenes::RustScene, theme::Appearance};
        use tempest_ui::theme_adapter::ThemeAdapter;

        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/rust-sample")
            .canonicalize()
            .unwrap();
        let scene = tempest_ui::state::scenes::find("rust-highlight").unwrap();
        let kind = RustScene::Highlight;
        assert_eq!(
            scene.steps,
            &[Step::ShowShell, Step::MainTree, Step::Rust(kind)]
        );
        assert!(scene.tree_required);
        assert_eq!(rust_kind(scene), Some(kind));

        for appearance in [Appearance::Dark, Appearance::Light] {
            let (owner, mut visual) = analysis_test_window(root.clone(), cx);
            visual.update(|window, cx| {
                cx.set_global(ThemeAdapter::new(appearance));
                owner.update(cx, |view, cx| {
                    view.prepare_rust_scene_driver("/usr/bin:/bin".into());
                    assert!(!view.rust_scene_ready(kind));
                    arrange(scene, false, view, window, cx);
                });
            });
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                visual.run_until_parked();
                visual.update(|window, cx| {
                    window.refresh();
                    window.draw(cx).clear(cx);
                });
                if visual.update(|window, cx| {
                    owner.update(cx, |view, cx| advance_rust_scene(kind, view, window, cx))
                }) {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "{appearance:?} did not reach readiness"
                );
            }
            assert!(owner.read_with(&visual, |view, cx| view.tree_scene_ready(cx)));
            assert!(root.join(kind.file()).is_file());
        }
    }

    #[gpui::test]
    fn bookmarks_gutter_scene_uses_the_project_tree_and_the_driver_hook(
        cx: &mut gpui::TestAppContext,
    ) {
        use tempest_ui::state::scenes::{NavWorkbenchScene, find};

        let scene = find("bookmarks-gutter").unwrap();
        let kind = NavWorkbenchScene::BookmarksGutter;
        assert_eq!(
            scene.steps,
            &[Step::ShowShell, Step::MainTree, Step::NavWorkbench(kind)]
        );
        assert_eq!(nav_workbench_kind(scene), Some(kind));
        assert!(scene.tree_required);
        let support = tempfile::tempdir().unwrap();
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/ts-sample")
            .canonicalize()
            .unwrap();
        let window = open_chrome_test_window(
            cx,
            Some(&root),
            support.path(),
            tempest_ui::theme_adapter::capture_size(),
        );
        let owner = window.root(cx).unwrap();
        let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        visual.update(|window, cx| {
            owner.update(cx, |view, cx| {
                if view.trust_dialog_visible() {
                    view.answer_folder_trust(false, cx);
                }
                assert!(!advance_nav_workbench_scene(
                    kind,
                    scene.tree_required,
                    view,
                    window,
                    cx
                ));
                assert!(view.open_document_ids().is_empty());
                arrange(scene, false, view, window, cx);
            });
        });
        for _ in 0..8 {
            visual.run_until_parked();
            visual.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
            });
            if visual.update(|window, cx| {
                owner.update(cx, |view, cx| {
                    advance_nav_workbench_scene(kind, scene.tree_required, view, window, cx)
                })
            }) {
                return;
            }
        }
        panic!("bookmarks gutter driver hook did not reach readiness");
    }

    #[gpui::test]
    fn bookmark_popup_scenes_reach_readiness_with_the_project_tree(cx: &mut gpui::TestAppContext) {
        use tempest_ui::state::scenes::{NavWorkbenchScene, find};

        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/ts-sample")
            .canonicalize()
            .unwrap();
        for (name, kind) in [
            (
                "bookmarks-mnemonic-picker",
                NavWorkbenchScene::BookmarksMnemonicPicker,
            ),
            ("bookmarks-popup", NavWorkbenchScene::BookmarksPopup),
        ] {
            let scene = find(name).unwrap();
            assert_eq!(
                scene.steps,
                &[Step::ShowShell, Step::MainTree, Step::NavWorkbench(kind)]
            );
            assert!(scene.tree_required);
            assert_eq!(nav_workbench_kind(scene), Some(kind));

            let support = tempfile::tempdir().unwrap();
            let window = open_chrome_test_window(
                cx,
                Some(&root),
                support.path(),
                tempest_ui::theme_adapter::capture_size(),
            );
            let owner = window.root(cx).unwrap();
            let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
            visual.run_until_parked();
            visual.update(|window, cx| {
                owner.update(cx, |view, cx| {
                    if view.trust_dialog_visible() {
                        view.answer_folder_trust(false, cx);
                    }
                    arrange(scene, false, view, window, cx);
                });
            });
            let ready = (0..12).any(|_| {
                visual.run_until_parked();
                visual.update(|window, cx| {
                    window.refresh();
                    window.draw(cx).clear(cx);
                    owner.update(cx, |view, cx| {
                        advance_nav_workbench_scene(kind, scene.tree_required, view, window, cx)
                    })
                })
            });
            assert!(ready, "{name} did not reach readiness");
            visual.run_until_parked();
            visual.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
            });
            assert!(
                visual.debug_bounds(name).is_some(),
                "{name} was not painted"
            );
            visual.update(|window, _| window.remove_window());
        }
    }

    #[gpui::test]
    fn bookmarks_window_scenes_paint_without_arranging_the_project_tree(
        cx: &mut gpui::TestAppContext,
    ) {
        use tempest_ui::state::scenes::{NavWorkbenchScene, find};

        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/ts-sample")
            .canonicalize()
            .unwrap();
        for (name, kind, target) in [
            (
                "bookmarks-window",
                NavWorkbenchScene::BookmarksWindow,
                "bookmarks-window",
            ),
            (
                "bookmarks-window-empty",
                NavWorkbenchScene::BookmarksWindowEmpty,
                "bookmarks-window-empty",
            ),
            (
                "bookmarks-description-telex",
                NavWorkbenchScene::BookmarksDescriptionTelex,
                "bookmark-description-card",
            ),
        ] {
            let scene = find(name).unwrap();
            assert_eq!(scene.steps, &[Step::ShowShell, Step::NavWorkbench(kind)]);
            assert!(!scene.tree_required);
            assert_eq!(nav_workbench_kind(scene), Some(kind));
            let support = tempfile::tempdir().unwrap();
            let window = open_chrome_test_window(
                cx,
                Some(&root),
                support.path(),
                tempest_ui::theme_adapter::capture_size(),
            );
            let owner = window.root(cx).unwrap();
            let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
            visual.run_until_parked();
            visual.update(|window, cx| {
                owner.update(cx, |view, cx| {
                    if view.trust_dialog_visible() {
                        view.answer_folder_trust(false, cx);
                    }
                    arrange(scene, false, view, window, cx);
                });
            });
            let ready = (0..12).any(|_| {
                visual.run_until_parked();
                visual.update(|window, cx| {
                    window.refresh();
                    window.draw(cx).clear(cx);
                    owner.update(cx, |view, cx| {
                        advance_nav_workbench_scene(kind, scene.tree_required, view, window, cx)
                    })
                })
            });
            assert!(ready, "{name} did not reach readiness");
            assert!(
                visual.debug_bounds(target).is_some(),
                "{name} did not paint {target}"
            );
            if kind == NavWorkbenchScene::BookmarksWindow {
                assert!(
                    visual
                        .debug_bounds("bookmarks-detail-Fixture notes")
                        .is_some()
                );
            }
            let dock = visual.debug_bounds("dock").unwrap();
            let tab = visual.debug_bounds("dock-tab-bookmarks").unwrap();
            assert!(dock.contains(&tab.center()));
            assert!(visual.debug_bounds("project-region").is_some());
            visual.update(|window, _| window.remove_window());
        }
    }

    #[gpui::test]
    fn todo_window_scenes_use_the_project_tree_and_wait_for_the_index(
        cx: &mut gpui::TestAppContext,
    ) {
        use tempest_ui::state::scenes::{NavWorkbenchScene, find};

        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/ts-sample")
            .canonicalize()
            .unwrap();
        for (name, kind, target) in [
            ("todo-window", NavWorkbenchScene::TodoWindow, "todo-list"),
            (
                "todo-window-current-file",
                NavWorkbenchScene::TodoCurrentFile,
                "todo-list",
            ),
            (
                "todo-window-empty",
                NavWorkbenchScene::TodoEmpty,
                "todo-empty",
            ),
            (
                "todo-window-power-save",
                NavWorkbenchScene::TodoPowerSave,
                "todo-power-save",
            ),
        ] {
            let scene = find(name).unwrap();
            assert!(scene.tree_required);
            assert_eq!(
                scene.steps,
                &[Step::ShowShell, Step::MainTree, Step::NavWorkbench(kind)]
            );
            assert_eq!(nav_workbench_kind(scene), Some(kind));
            let support = tempfile::tempdir().unwrap();
            let window = open_chrome_test_window(
                cx,
                Some(&root),
                support.path(),
                tempest_ui::theme_adapter::capture_size(),
            );
            let owner = window.root(cx).unwrap();
            let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
            visual.run_until_parked();
            visual.update(|window, cx| {
                owner.update(cx, |view, cx| {
                    if view.trust_dialog_visible() {
                        view.answer_folder_trust(false, cx);
                    }
                    arrange(scene, false, view, window, cx);
                    assert!(!view.nav_workbench_scene_ready(kind));
                });
            });
            let ready = (0..16).any(|_| {
                visual.run_until_parked();
                visual.update(|window, cx| {
                    window.refresh();
                    window.draw(cx).clear(cx);
                    owner.update(cx, |view, cx| {
                        advance_nav_workbench_scene(kind, scene.tree_required, view, window, cx)
                    })
                })
            });
            assert!(ready, "{name} did not reach readiness");
            assert!(
                visual.debug_bounds(target).is_some(),
                "{name} did not paint {target}"
            );
            assert!(visual.debug_bounds("project-region").is_some());
            visual.update(|window, _| window.remove_window());
        }
    }

    #[gpui::test]
    fn todo_settings_scenes_use_the_project_tree_and_paint_the_expected_state(
        cx: &mut gpui::TestAppContext,
    ) {
        use tempest_ui::state::scenes::{NavWorkbenchScene, find};

        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/ts-sample")
            .canonicalize()
            .unwrap();
        for (name, kind, target) in [
            (
                "settings-todo",
                NavWorkbenchScene::TodoSettings,
                "settings-todo-case-0",
            ),
            (
                "settings-todo-telex",
                NavWorkbenchScene::TodoSettingsTelex,
                "settings-todo-field",
            ),
            (
                "settings-todo-invalid",
                NavWorkbenchScene::TodoSettingsInvalid,
                "settings-todo-error",
            ),
        ] {
            let scene = find(name).unwrap();
            assert!(scene.tree_required);
            assert_eq!(
                scene.steps,
                &[Step::ShowShell, Step::MainTree, Step::NavWorkbench(kind)]
            );
            assert_eq!(nav_workbench_kind(scene), Some(kind));

            let support = tempfile::tempdir().unwrap();
            let window = open_chrome_test_window(
                cx,
                Some(&root),
                support.path(),
                tempest_ui::theme_adapter::capture_size(),
            );
            let owner = window.root(cx).unwrap();
            let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
            visual.run_until_parked();
            visual.update(|window, cx| {
                owner.update(cx, |view, cx| {
                    if view.trust_dialog_visible() {
                        view.answer_folder_trust(false, cx);
                    }
                    arrange(scene, false, view, window, cx);
                });
            });
            let ready = (0..16).any(|_| {
                visual.run_until_parked();
                visual.update(|window, cx| {
                    window.refresh();
                    window.draw(cx).clear(cx);
                    owner.update(cx, |view, cx| {
                        advance_nav_workbench_scene(kind, scene.tree_required, view, window, cx)
                    })
                })
            });
            assert!(ready, "{name} did not reach readiness");
            visual.run_until_parked();
            assert!(visual.debug_bounds("project-region").is_some());
            assert!(visual.debug_bounds("settings-todo-page").is_some());
            assert!(
                visual.debug_bounds(target).is_some(),
                "{name} did not paint {target}"
            );
            visual.update(|window, _| window.remove_window());
        }
    }

    #[test]
    fn navigation_bar_scenes_use_the_project_tree_and_request_trust() {
        use tempest_ui::state::scenes::{NavWorkbenchScene::*, find};

        for (name, kind) in [
            ("navigation-bar", NavigationBar),
            ("navigation-bar-dropdown", NavigationBarDropdown),
            ("navigation-bar-filter-telex", NavigationBarFilterTelex),
            ("navigation-bar-focused", NavigationBarFocused),
        ] {
            let scene = find(name).unwrap();
            assert!(scene.tree_required);
            assert_eq!(
                scene.steps,
                &[Step::ShowShell, Step::MainTree, Step::NavWorkbench(kind)]
            );
            assert_eq!(nav_workbench_kind(scene), Some(kind));
            assert!(nav_workbench_trusted(Some(kind)));
        }
        assert!(!nav_workbench_trusted(Some(TodoWindow)));
        assert!(!nav_workbench_trusted(None));
    }

    #[test]
    fn scratch_scenes_use_the_project_tree_and_trust_the_editor() {
        use tempest_ui::state::scenes::{NavWorkbenchScene::*, find};

        for (name, kind) in [
            ("scratch-language-picker", ScratchLanguagePicker),
            ("scratch-language-picker-telex", ScratchLanguagePickerTelex),
            ("scratch-editor", ScratchEditor),
        ] {
            let scene = find(name).unwrap();
            assert!(scene.tree_required);
            assert_eq!(
                scene.steps,
                &[Step::ShowShell, Step::MainTree, Step::NavWorkbench(kind)]
            );
            assert_eq!(nav_workbench_kind(scene), Some(kind));
            assert_eq!(nav_workbench_trusted(Some(kind)), kind == ScratchEditor);
        }
    }

    #[test]
    fn scratches_tree_uses_the_project_tree_and_nav_workbench_driver() {
        use tempest_ui::state::scenes::{NavWorkbenchScene::ScratchesTree, find};

        let scene = find("scratches-tree").unwrap();
        assert!(scene.tree_required);
        assert!(!scene.tooltip_required);
        assert_eq!(
            scene.steps,
            &[
                Step::ShowShell,
                Step::MainTree,
                Step::NavWorkbench(ScratchesTree)
            ]
        );
        assert_eq!(nav_workbench_kind(scene), Some(ScratchesTree));
        assert!(!nav_workbench_trusted(Some(ScratchesTree)));
    }

    #[gpui::test]
    fn frameworks_scenes_use_the_project_tree_and_open_highlighted_documents(
        cx: &mut gpui::TestAppContext,
    ) {
        let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures");
        for (name, fixture) in [
            ("fw-vue-sfc-highlight", "vue-sample"),
            ("fw-svelte-highlight", "svelte-sample"),
            ("fw-vue-status-not-installed", "vue-sample"),
            ("fw-vue-status-untrusted", "vue-sample"),
            ("fw-settings-frameworks", "alias-sample"),
            ("fw-vue-completion", "vue-sample"),
            ("fw-vue-diagnostics", "vue-sample"),
            ("fw-vue-hover", "vue-sample"),
            ("fw-angular-template-completion", "angular-sample"),
            ("fw-angular-inline-template-diagnostics", "angular-sample"),
            ("fw-svelte-completion", "svelte-sample"),
            ("fw-svelte-diagnostics", "svelte-sample"),
            ("fw-sveltekit-route-markers", "svelte-sample"),
            ("fw-vue-structure", "vue-sample"),
            ("fw-watchers-run-console", "watchers-sample"),
            ("fw-angular-run-configs", "angular-sample"),
            ("fw-watchers-settings-list", "watchers-sample"),
            ("fw-watchers-settings-editor", "watchers-sample"),
            ("fw-watchers-settings-telex", "watchers-sample"),
            ("fw-watchers-settings-validation", "watchers-sample"),
            ("fw-watchers-error-status", "watchers-sample"),
            ("fw-watchers-paused", "watchers-sample"),
            ("fw-alias-import-completion", "alias-sample"),
            ("fw-settings-frameworks-manual-alias", "alias-sample"),
            ("fw-alias-find-usages", "alias-sample"),
            ("fw-alias-project-errors-unsupported", "alias-sample"),
            ("fw-npm-hints-inlay", "npm-hints-sample"),
            ("fw-npm-hints-hover", "npm-hints-sample"),
            ("fw-npm-upgrade-intention", "npm-hints-sample"),
            ("fw-npm-safe-candidate-hover", "npm-hints-sample"),
            ("fw-npm-safe-candidate-fix", "npm-hints-sample"),
        ] {
            let root = fixtures.join(fixture).canonicalize().unwrap();
            let scene = tempest_ui::state::scenes::find(name).unwrap();
            let kind = frameworks_kind(scene).unwrap();
            // The capture driver also copies watcher fixtures outside the source
            // checkout. Trusting the checkout fixture prompts for repository trust.
            let copy = (kind.requires_watcher_trust() || kind.alias_scene() || kind.npm_scene())
                .then(|| tempfile::tempdir().unwrap());
            let root = if let Some(copy) = &copy {
                if kind.npm_scene() {
                    copy_npm_scene_fixture(&root, copy.path());
                }
                let files: &[&str] = if kind.alias_scene() {
                    &[
                        "vite.config.ts",
                        "tsconfig.json",
                        "src/main.ts",
                        "src/components/Button.ts",
                        "src/assets/logo.ts",
                        "src/lib/format.ts",
                        "config/custom.vite.config.ts",
                    ]
                } else if kind.npm_scene() {
                    &[]
                } else {
                    &[
                        ".tempest/watchers.json",
                        "styles/app.scss",
                        "styles/_tokens.scss",
                        "tools/echo-tool.sh",
                        "README.md",
                    ]
                };
                for relative in files {
                    let destination = copy.path().join(relative);
                    std::fs::create_dir_all(destination.parent().unwrap()).unwrap();
                    std::fs::copy(root.join(relative), destination).unwrap();
                }
                copy.path().canonicalize().unwrap()
            } else {
                root
            };
            let (owner, mut visual) = analysis_test_window(root, cx);
            let trust_directory = tempfile::tempdir().unwrap();
            assert!(matches!(
                scene.steps,
                [Step::ShowShell, Step::MainTree, Step::Frameworks(_)]
            ));
            visual.update(|window, cx| {
                window.activate_window();
                owner.update(cx, |view, cx| {
                    view.prepare_frameworks_scene_driver();
                    if kind.requires_watcher_trust() || kind.alias_scene() {
                        view.begin_folder_trust(trust_directory.path().to_owned(), cx);
                    }
                    assert!(!view.frameworks_scene_ready(kind));
                    arrange(scene, false, view, window, cx);
                });
            });
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                if name == "fw-alias-find-usages" || kind.npm_scene() {
                    visual.executor().advance_clock(Duration::from_millis(32));
                }
                visual.run_until_parked();
                visual.update(|window, cx| {
                    window.refresh();
                    window.draw(cx).clear(cx);
                });
                if visual.update(|window, cx| {
                    owner.update(cx, |view, cx| {
                        if (kind.requires_watcher_trust() || kind.alias_scene())
                            && view.trust_dialog_visible()
                        {
                            view.answer_folder_trust(true, cx);
                            return false;
                        }
                        advance_frameworks_scene(kind, view, window, cx)
                    })
                }) {
                    break;
                }
                assert!(Instant::now() < deadline, "{name} did not reach readiness");
            }
        }
    }

    fn copy_npm_scene_fixture(from: &std::path::Path, to: &std::path::Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let destination = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_npm_scene_fixture(&entry.path(), &destination);
            } else {
                std::fs::copy(entry.path(), destination).unwrap();
            }
        }
    }
}

fn nav_workbench_code_vision(kind: Option<tempest_ui::state::scenes::NavWorkbenchScene>) -> bool {
    use tempest_ui::state::scenes::NavWorkbenchScene::{CodeVision, CodeVisionSoftWrap};
    use tempest_ui::state::scenes::NavWorkbenchScene::{
        CodeVisionImplementations, CodeVisionUsages,
    };
    matches!(kind, Some(CodeVision | CodeVisionSoftWrap))
        || matches!(kind, Some(CodeVisionUsages | CodeVisionImplementations))
}

#[test]
fn nav_workbench_scenes_code_vision_uses_the_tree_and_trusted_server() {
    use tempest_ui::state::scenes::{NavWorkbenchScene, find};
    for (name, kind) in [
        ("code-vision", NavWorkbenchScene::CodeVision),
        (
            "code-vision-soft-wrap",
            NavWorkbenchScene::CodeVisionSoftWrap,
        ),
    ] {
        let scene = find(name).unwrap();
        assert!(scene.tree_required);
        assert_eq!(
            scene.steps,
            &[Step::ShowShell, Step::MainTree, Step::NavWorkbench(kind)]
        );
        assert_eq!(nav_workbench_kind(scene), Some(kind));
        assert!(nav_workbench_code_vision(Some(kind)));
        assert!(nav_workbench_trusted(Some(kind)));
    }
}

#[test]
fn code_vision_click_and_settings_scenes_use_the_project_tree() {
    use tempest_ui::state::scenes::{NavWorkbenchScene, find};
    for (name, kind, trusted) in [
        (
            "code-vision-usages",
            NavWorkbenchScene::CodeVisionUsages,
            true,
        ),
        (
            "code-vision-implementations",
            NavWorkbenchScene::CodeVisionImplementations,
            true,
        ),
        (
            "settings-code-vision",
            NavWorkbenchScene::CodeVisionSettings,
            false,
        ),
    ] {
        let scene = find(name).unwrap();
        assert!(scene.tree_required);
        assert_eq!(
            scene.steps,
            &[Step::ShowShell, Step::MainTree, Step::NavWorkbench(kind)]
        );
        assert_eq!(nav_workbench_kind(scene), Some(kind));
        assert_eq!(nav_workbench_trusted(Some(kind)), trusted);
    }
}

#[test]
fn view_mode_scenes_use_the_nav_workbench_hook_with_docks_hidden() {
    use tempest_ui::state::scenes::{NavWorkbenchScene, find};
    for (name, kind) in [
        (
            "view-distraction-free",
            NavWorkbenchScene::ViewDistractionFree,
        ),
        ("view-presentation", NavWorkbenchScene::ViewPresentation),
    ] {
        let scene = find(name).unwrap();
        assert!(!scene.tree_required);
        assert_eq!(scene.steps, &[Step::ShowShell, Step::NavWorkbench(kind)]);
        assert_eq!(nav_workbench_kind(scene), Some(kind));
    }
}

#[test]
fn quick_switch_scenes_use_the_project_tree_and_nav_workbench_hook() {
    use tempest_ui::state::scenes::{NavWorkbenchScene, find};
    for (name, kind) in [
        ("quick-switch", NavWorkbenchScene::QuickSwitch),
        ("quick-switch-theme", NavWorkbenchScene::QuickSwitchTheme),
        ("quick-switch-look", NavWorkbenchScene::QuickSwitchLook),
        (
            "quick-switch-filter-telex",
            NavWorkbenchScene::QuickSwitchFilterTelex,
        ),
    ] {
        let scene = find(name).unwrap();
        assert!(scene.tree_required);
        assert_eq!(
            scene.steps,
            &[Step::ShowShell, Step::MainTree, Step::NavWorkbench(kind)]
        );
        assert_eq!(nav_workbench_kind(scene), Some(kind));
    }
}

#[test]
fn additional_nav_workbench_scenes_are_registered() {
    use tempest_ui::state::scenes::{NavWorkbenchScene, find};
    for (name, kind, tree_required) in [
        ("view-zen", NavWorkbenchScene::ViewZen, false),
        (
            "quick-switch-view-mode",
            NavWorkbenchScene::QuickSwitchViewMode,
            true,
        ),
        (
            "quick-switch-keymap",
            NavWorkbenchScene::QuickSwitchKeymap,
            true,
        ),
    ] {
        let scene = find(name).unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(scene.tree_required, tree_required);
        assert_eq!(scene.steps.contains(&Step::MainTree), tree_required);
        assert_eq!(nav_workbench_kind(scene), Some(kind));
    }
}

fn test_debug_kind(scene: &Scene) -> Option<tempest_ui::state::test_debug_scenes::TestDebugScene> {
    scene.steps.iter().find_map(|step| match step {
        Step::TestDebug(kind) => Some(*kind),
        _ => None,
    })
}

fn advance_test_debug_scene(
    kind: tempest_ui::state::test_debug_scenes::TestDebugScene,
    fixture: Option<&std::path::Path>,
    view: &mut tempest_ui::foundation::Foundation,
    window: &mut Window,
    cx: &mut gpui::Context<tempest_ui::foundation::Foundation>,
) -> bool {
    if !view.test_debug_scene_ready(kind) {
        view.arrange_test_debug_scene(kind, fixture, window, cx);
    }
    view.test_debug_scene_ready(kind)
}

#[test]
fn the_driver_routes_test_debug_scenes() {
    use tempest_ui::state::test_debug_scenes::TestDebugScene;

    for kind in TestDebugScene::ALL {
        let scene = Scene {
            name: "test-debug-route",
            tree_required: false,
            tooltip_required: false,
            steps: Box::leak(Box::new([Step::ShowShell, Step::TestDebug(kind)])),
        };
        assert_eq!(test_debug_kind(&scene), Some(kind));
        let fixture = crate::test_debug_fixture::build(kind).unwrap();
        assert_eq!(fixture.is_some(), !kind.fixture_files().is_empty());
        if let Some((_temporary, root)) = fixture {
            for (relative, source) in kind.fixture_files() {
                assert_eq!(
                    std::fs::read_to_string(root.join(relative)).unwrap(),
                    *source
                );
            }
        }
    }
    assert_eq!(
        test_debug_kind(tempest_ui::state::scenes::find("services").unwrap()),
        None
    );
}
