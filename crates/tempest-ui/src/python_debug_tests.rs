use super::*;
use crate::{
    actions,
    project_switch::OpenRecentProject,
    python_test_support::write_python_tool,
    run_tests::{Fixture, wait},
    state::{python_scenes::PythonScene, tooltip::Rect},
};
use gpui::{TestAppContext, prelude::*};
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    thread,
    time::{Duration, Instant},
};

fn install(f: &Fixture, dir: &str, name: &str, installed: bool, mode: &str) -> PathBuf {
    let env = f.project.join(dir);
    let bin = env.join("bin");
    fs::create_dir_all(&bin).unwrap();
    if installed {
        let module = env.join("lib/python3.12/site-packages/debugpy");
        fs::create_dir_all(&module).unwrap();
        fs::write(module.join("__init__.py"), "").unwrap();
    }
    fs::write(f.project.join("debugpy-mode"), mode).unwrap();
    fs::write(
        f.project.join("fake_debugpy_adapter.py"),
        include_bytes!("../../tempest-dap/src/bridge/fake_debugpy_adapter.py"),
    )
    .unwrap();
    write_python_tool(&bin, name, include_bytes!("python_debug/fake-python.sh"))
}

fn configure(
    f: &Fixture,
    entry: (&str, &str),
    launcher: &str,
    system: Option<&Path>,
    cx: &mut TestAppContext,
) {
    let expected = system.map_or_else(|| f.project.join(".venv/bin/python"), Path::to_owned);
    fs::create_dir_all(f.project.join(".tempest")).unwrap();
    fs::write(f.project.join("app.py"), "answer = 42\n").unwrap();
    fs::write(
        f.project.join(tempest_run::CONFIG_PATH),
        json!({
            "configurations": [{"name": "App", "type": "python", (entry.0): entry.1,
                "args": ["arg with spaces", ""], "cwd": ".", "launcher": launcher}]
        })
        .to_string(),
    )
    .unwrap();
    f.view(cx).update(cx, |view, cx| {
        view.debug.spawn_worker = true;
        if let Some(bin) = system.and_then(Path::parent) {
            view.lsp_environment.path = bin.into();
        }
        view.sync_python_interpreters(true, cx);
        view.load_run_configurations(f.project.clone(), cx);
    });
    wait(cx, |cx| {
        f.view(cx).read_with(cx, |view, _| {
            view.run_configs
                .selected()
                .is_some_and(|config| matches!(config.target, Target::Python(_)))
                && view
                    .python
                    .model
                    .current()
                    .is_some_and(|entry| entry.path.as_deref() == Some(expected.as_path()))
                && view.debug_disabled_reason() != Some("Checking debugpy availability")
        })
    });
}

fn pid(root: &Path, name: &str) -> Option<i32> {
    fs::read_to_string(root.join(name))
        .ok()?
        .trim()
        .parse()
        .ok()
}

fn start_python_session(f: &Fixture, cx: &mut TestAppContext) -> (Value, [i32; 3]) {
    cx.dispatch_action(f.window.into(), actions::DebugSelected);
    wait(cx, |_| pid(&f.project, "debuggee").is_some());
    let pids = ["bridge", "adapter", "debuggee"].map(|name| pid(&f.project, name).unwrap());
    assert_eq!(unsafe { libc::getpgid(pids[2]) }, pids[2]);
    assert_ne!(unsafe { libc::getpgid(pids[1]) }, pids[2]);
    (
        serde_json::from_slice(&fs::read(f.project.join("launch.json")).unwrap()).unwrap(),
        pids,
    )
}

fn assert_reaped(pids: &[i32]) {
    let deadline = Instant::now() + Duration::from_secs(3);
    for &pid in pids {
        while unsafe { libc::kill(pid, 0) } == 0 {
            assert!(Instant::now() < deadline, "debug process {pid} survived");
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ESRCH)
        );
    }
}

#[gpui::test]
fn debug_starts_a_python_session_with_the_selected_interpreter(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    let interpreter = install(&f, ".venv", "python", true, "normal");
    configure(&f, ("script", "app.py"), "interpreter", None, cx);
    let (launch, pids) = start_python_session(&f, cx);
    assert_eq!(launch["python"], json!([interpreter]));
    assert_eq!(launch["program"], json!(f.project.join("app.py")));
    assert_eq!(launch["args"], json!(["arg with spaces", ""]));
    assert_eq!(launch["cwd"], json!(f.project));
    assert!(!f.project.join("debugpy-probe").exists());
    cx.quit();
    assert_reaped(&[pids[0], pids[1], pids[2], -pids[2]]);
}

#[gpui::test]
fn the_uv_launcher_debugs_by_module_with_the_project_environment(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    let project = install(&f, ".venv", "python", true, "normal");
    let alternate = install(&f, "venv", "python", false, "normal");
    configure(&f, ("module", "pkg.app"), "uv", None, cx);
    f.view(cx).update(cx, |view, cx| {
        view.select_python_interpreter(&alternate, cx)
    });
    let (launch, pids) = start_python_session(&f, cx);
    assert_eq!(launch["module"], "pkg.app");
    assert!(launch["program"].is_null());
    assert_eq!(launch["python"], json!([project]));
    cx.update(|app| {
        app.dispatch_action(&OpenRecentProject {
            path: f.next.clone(),
        })
    });
    wait(cx, |cx| {
        f.view(cx)
            .read_with(cx, |view, _| view.project_root.as_ref() == Some(&f.next))
    });
    assert_reaped(&[pids[0], pids[1], pids[2], -pids[2]]);
}

#[gpui::test]
fn debug_is_disabled_with_the_hint_and_copy_when_debugpy_is_missing(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    fs::write(f.project.join("uv.lock"), "").unwrap();
    install(&f, ".venv", "python", false, "normal");
    configure(&f, ("module", "app"), "interpreter", None, cx);
    let view = f.view(cx);
    view.update(cx, |view, cx| {
        assert_eq!(view.debug_disabled_reason(), Some(MISSING));
        assert!(view.action_context().can_run_selected);
        view.toggle_python_interpreter_menu(
            Rect {
                x: 10.,
                y: 10.,
                width: 20.,
                height: 20.,
            },
            cx,
        );
        let menu = &mut view.menu.as_mut().unwrap().state;
        let rows = &menu.levels[0].rows;
        let command = rows
            .iter()
            .position(|row| row.title() == "uv add --dev debugpy")
            .unwrap();
        assert_eq!(rows[command - 1].title(), "debugpy is not installed in uv");
        assert_eq!(rows[command + 1].title(), "Copy");
    });
    f.window
        .update(cx, |_, window, cx| {
            view.update(cx, |view, cx| {
                let menu = &mut view.menu.as_mut().unwrap().state;
                let command = menu.levels[0]
                    .rows
                    .iter()
                    .position(|row| row.title() == "uv add --dev debugpy")
                    .unwrap();
                let effect = menu.activate(0, command + 1);
                view.menu_effect(effect, window, cx);
                assert_eq!(
                    cx.read_from_clipboard().unwrap().text().as_deref(),
                    Some("uv add --dev debugpy")
                );
            })
        })
        .unwrap();
    cx.dispatch_action(f.window.into(), actions::DebugSelected);
    assert!(!f.project.join("bridge").exists());
}

#[gpui::test]
fn the_system_interpreter_is_checked_when_debug_is_pressed(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    let interpreter = install(&f, "system", "python3", false, "normal");
    fs::write(f.project.join("debugpy-probe-passes"), "").unwrap();
    configure(&f, ("module", "app"), "interpreter", Some(&interpreter), cx);
    assert!(!f.project.join("debugpy-probe").exists());
    let (launch, _) = start_python_session(&f, cx);
    assert_eq!(launch["python"], json!([interpreter]));
    let cwd = fs::read_to_string(f.project.join("debugpy-probe")).unwrap();
    assert!(!Path::new(cwd.trim()).starts_with(&f.project));
    cx.quit();
}

#[gpui::test]
fn a_project_debugpy_folder_is_not_detected_as_installed(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    let interpreter = install(&f, "system", "python3", false, "normal");
    fs::create_dir(f.project.join("debugpy")).unwrap();
    fs::write(f.project.join("debugpy/__init__.py"), "").unwrap();
    configure(&f, ("module", "app"), "interpreter", Some(&interpreter), cx);
    cx.dispatch_action(f.window.into(), actions::DebugSelected);
    wait_for_missing(&f, cx);
    assert!(f.project.join("debugpy-probe").exists());
    assert!(!f.project.join("bridge").exists());
}

fn wait_for_missing(f: &Fixture, cx: &mut TestAppContext) {
    wait(cx, |cx| {
        f.view(cx).read_with(cx, |view, _| {
            view.debug.controller.failure.as_deref() == Some(MISSING)
                && view.debug_disabled_reason() == Some(MISSING)
                && view.python_debug_hint().is_some()
        })
    });
}

#[gpui::test]
fn an_adapter_import_error_becomes_the_hint(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    install(&f, ".venv", "python", true, "missing");
    configure(&f, ("module", "app"), "interpreter", None, cx);
    cx.dispatch_action(f.window.into(), actions::DebugSelected);
    wait_for_missing(&f, cx);
    assert!(f.project.join("bridge").exists());
}

#[gpui::test]
fn debug_requires_a_trusted_folder(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, false);
    install(&f, ".venv", "python", true, "normal");
    configure(&f, ("module", "app"), "interpreter", None, cx);
    f.view(cx).read_with(cx, |view, _| {
        assert_eq!(
            view.debug_disabled_reason(),
            Some(crate::npm_scripts::TRUST_NOTICE)
        )
    });
    cx.dispatch_action(f.window.into(), actions::DebugSelected);
    assert!(!f.project.join("bridge").exists());
}

#[gpui::test]
fn project_switch_cancels_a_system_debugpy_probe(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    let interpreter = install(&f, "system", "python3", false, "normal");
    fs::write(f.project.join("debugpy-probe-sleeps"), "").unwrap();
    configure(&f, ("module", "app"), "interpreter", Some(&interpreter), cx);
    cx.dispatch_action(f.window.into(), actions::DebugSelected);
    wait(cx, |_| pid(&f.project, "debugpy-probe-pid").is_some());
    let probe = pid(&f.project, "debugpy-probe-pid").unwrap();
    cx.update(|app| {
        app.dispatch_action(&OpenRecentProject {
            path: f.next.clone(),
        })
    });
    wait(cx, |cx| {
        f.view(cx)
            .read_with(cx, |view, _| view.project_root.as_ref() == Some(&f.next))
    });
    assert_reaped(&[probe, -probe]);
}

#[gpui::test]
fn the_debug_hint_scene_disables_the_toolbar_in_both_themes(cx: &mut TestAppContext) {
    use crate::{
        refactor_test_support::Workbench,
        state::{theme::Appearance, trust::FolderTrust},
        theme_adapter::ThemeAdapter,
        tree::TreeScene,
    };
    let root = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    let scene = PythonScene::DebugHint;
    let file = root.path().join(scene.file());
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, "answer = 42\n").unwrap();
    fs::write(root.path().join("uv.lock"), "").unwrap();
    for appearance in [Appearance::Dark, Appearance::Light] {
        let mut work = Workbench::new(root.path(), cx);
        work.update(|view, window, cx| {
            cx.set_global(ThemeAdapter::new(appearance));
            view.folder_trust = Some(
                FolderTrust::load(root.path().into(), support.path().into())
                    .persist()
                    .0,
            );
            view.prepare_python_scene_driver();
            view.arrange_tree(TreeScene::Python(scene.file()), cx);
            view.arrange_python_scene(scene, window, cx);
        });
        work.until("the Python fixture did not open", |work| {
            work.read(|view, _| view.web_document_ready(scene.file()))
        });
        work.update(|view, window, cx| view.arrange_python_scene(scene, window, cx));
        work.settle();
        work.update(|view, window, cx| view.arrange_python_scene(scene, window, cx));
        work.until("the Python debug hint did not settle", |work| {
            work.read(|view, _| view.python_scene_ready(scene))
        });
        assert!(work.bounds("toolbar-debug").is_some());
        work.read(|view, _| {
            assert!(!view.can_debug_selected());
            assert_eq!(
                view.tooltips.content_for("toolbar-debug").unwrap().lines(),
                [MISSING]
            );
        });
    }
}

#[gpui::test]
fn project_switch_reaps_a_running_python_debug_session(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    install(&f, ".venv", "python", true, "normal");
    configure(&f, ("script", "app.py"), "interpreter", None, cx);
    let (_, pids) = start_python_session(&f, cx);
    cx.update(|app| {
        app.dispatch_action(&OpenRecentProject {
            path: f.next.clone(),
        })
    });
    wait(cx, |cx| {
        f.view(cx)
            .read_with(cx, |view, _| view.project_root.as_ref() == Some(&f.next))
    });
    assert_reaped(&[pids[0], pids[1], pids[2], -pids[2]]);
}
