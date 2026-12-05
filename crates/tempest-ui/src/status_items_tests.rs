use std::{fs, time::Instant};

use gpui::{Modifiers, MouseButton, TestAppContext, size};
use tempest_process::ExitStatus;
use tempest_run::Target;

use crate::{
    keep_awake,
    refactor_test_support::Workbench,
    state::{
        dock::ToolWindowId,
        keep_awake::{Held, Mode},
        runs::{Identity, State},
        settings::{self, Settings},
        status_items::{Item, count_label, enabled, keep_awake_tooltip},
        tooltip::Content,
    },
    terminal::Environment,
    theme_adapter::{ThemeAdapter, length},
};

const CLUSTER: &str = "status-items";
const KEEP_AWAKE: &str = "status-item-keep-awake";
const TERMINALS: &str = "status-item-terminals";
const PORTS: &str = "status-item-ports";
const BACKGROUND_TASKS: &str = "status-item-background-tasks";
const TERMINALS_COUNT: &str = "status-item-terminals-count";

fn resize(work: &mut Workbench, width: f32) {
    work.visual
        .simulate_resize(size(length(width), length(900.)));
    work.settle();
}

#[test]
fn items_follow_status_bar_order_and_visibility_settings() {
    assert_eq!(
        enabled(&Settings::default()),
        [
            Item::KeepAwake,
            Item::Terminals,
            Item::Ports,
            Item::BackgroundTasks
        ]
    );
    let settings = Settings {
        status_bar_items_keep_awake: false,
        status_bar_items_ports: false,
        ..Settings::default()
    };
    assert_eq!(enabled(&settings), [Item::Terminals, Item::BackgroundTasks]);
    assert_eq!(count_label(99), "99");
    assert_eq!(count_label(100), "99+");
}

#[gpui::test]
fn the_cluster_ends_at_the_status_bar_content_edge(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(dir.path(), cx);
    let path = work.write("note.txt", "first line\n");
    work.open(&path);
    resize(&mut work, 1440.);
    let inset = work.read(|_, cx| length(cx.global::<ThemeAdapter>().scales.space.step_3));
    let bar = work.bounds("statusbar").unwrap();
    let cluster = work.bounds(CLUSTER).unwrap();
    let keep_awake = work.bounds(KEEP_AWAKE).unwrap();
    let terminals = work.bounds(TERMINALS).unwrap();
    let ports = work.bounds(PORTS).unwrap();
    let background_tasks = work.bounds(BACKGROUND_TASKS).unwrap();
    assert_eq!(cluster.right(), bar.right() - inset);
    assert_eq!(background_tasks.right(), cluster.right());
    assert_eq!(ports.right(), background_tasks.left());
    assert_eq!(terminals.right(), ports.left());
    assert_eq!(keep_awake.right(), terminals.left());
    assert!(work.bounds("caret-position").unwrap().right() <= cluster.left());
    assert!(work.bounds("language-server-status").unwrap().right() <= cluster.left());
}

#[gpui::test]
fn status_items_reappear_after_widening_the_window(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(dir.path(), cx);
    let path = work.write("note.txt", "first line\n");
    work.open(&path);
    work.update(|view, _, cx| {
        view.settings_error = Some(tempest_project::jsonc::ConfigError::at(
            "settings.json",
            "",
            0,
            "Long error message ".repeat(100),
        ));
        cx.notify();
    });
    resize(&mut work, 360.);
    assert!(work.bounds(CLUSTER).is_some());
    assert!(work.bounds(KEEP_AWAKE).is_none());
    assert!(work.bounds(TERMINALS).is_none());
    assert!(work.bounds(PORTS).is_none());
    assert!(work.bounds(BACKGROUND_TASKS).is_none());
    resize(&mut work, 1440.);
    assert!(work.bounds(KEEP_AWAKE).is_some());
    assert!(work.bounds(TERMINALS).is_some());
    assert!(work.bounds(PORTS).is_some());
    assert!(work.bounds(BACKGROUND_TASKS).is_some());
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn choosing_on_persists_the_mode_and_holds_the_assertion(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(dir.path(), cx);
    work.update(|view, _, _| view.config_directory = Some(config.path().into()));
    resize(&mut work, 1440.);
    work.click(KEEP_AWAKE);
    work.read(|view, _| {
        assert!(view.status_item_menu_visible());
        let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
        assert!(rows.iter().map(|row| (row.title(), row.checked)).eq([
            ("Off", true),
            ("While Running", false),
            ("On", false),
        ]));
    });
    work.click("menu-row-0-2");
    let text = fs::read_to_string(config.path().join("settings.json")).unwrap();
    assert!(text.contains("\"keepAwake.mode\": \"on\""));
    work.read(|view, cx| {
        assert_eq!(view.settings.keep_awake_mode, Mode::On);
        assert_eq!(keep_awake::held(cx), Held::On);
        assert_eq!(
            view.tooltips.content_for(KEEP_AWAKE),
            Some(Content::Text(keep_awake_tooltip(Held::On))),
        );
    });
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn hiding_the_item_does_not_release_the_assertion(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(dir.path(), cx);
    work.update(|view, _, cx| {
        view.apply_settings(
            Ok(Settings {
                keep_awake_mode: Mode::On,
                status_bar_items_keep_awake: false,
                status_bar_items_terminals: false,
                status_bar_items_ports: false,
                ..Settings::default()
            }),
            cx,
        );
    });
    resize(&mut work, 1440.);
    assert!(work.bounds(KEEP_AWAKE).is_none());
    assert!(work.bounds(BACKGROUND_TASKS).is_some());
    work.read(|_, cx| assert_eq!(keep_awake::held(cx), Held::On));

    work.update(|view, _, cx| {
        view.settings.status_bar_items_background_tasks = false;
        cx.notify();
    });
    work.settle();
    assert!(work.bounds(CLUSTER).is_none());
}

#[test]
fn keep_awake_tooltips_explain_every_state_and_the_sleep_limits() {
    for (held, explanation) in [
        (Held::Off, "is off"),
        (Held::Idle, "waiting for a run, test, or debug session"),
        (
            Held::Active,
            "while a run, test, or debug session is active",
        ),
        (Held::On, "while Tempest is open"),
        (Held::Failed, "could not prevent idle sleep"),
    ] {
        let tooltip = keep_awake_tooltip(held);
        assert!(tooltip.contains(explanation), "{tooltip}");
        assert!(tooltip.contains("display can still sleep"), "{tooltip}");
        assert!(tooltip.contains("closing the lid"), "{tooltip}");
    }
    assert!(keep_awake_tooltip(Held::Failed).contains("retry"));
}

fn right_click(work: &mut Workbench, selector: &'static str) {
    let at = work
        .bounds(selector)
        .unwrap_or_else(|| panic!("missing {selector}"))
        .center();
    work.visual
        .simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
    work.visual
        .simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
    work.settle();
}

#[gpui::test]
fn the_status_bar_checkbox_menu_persists_visibility_and_opens_from_old_segments(
    cx: &mut TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(dir.path(), cx);
    work.update(|view, _, _| view.config_directory = Some(config.path().into()));
    let path = work.write("note.json", "{\"enabled\": true}\n");
    work.open(&path);
    resize(&mut work, 1440.);

    right_click(&mut work, "statusbar");
    work.read(|view, _| {
        assert!(view.status_item_menu_visible());
        let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
        assert!(rows.iter().map(|row| (row.title(), row.checked)).eq([
            ("Keep Awake", true),
            ("Terminals", true),
            ("Ports", true),
            ("Background Tasks", true),
        ]));
    });
    work.click("menu-row-0-2");
    assert!(work.bounds(PORTS).is_none());
    let path = config.path().join("settings.json");
    let written = fs::read_to_string(&path).unwrap();
    assert!(written.contains("\"statusBar.items.ports\": false"));
    assert!(
        !settings::load(&Settings::default(), Some(&written))
            .unwrap()
            .status_bar_items_ports
    );

    right_click(&mut work, "highlighting-level");
    work.read(|view, _| {
        let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
        assert_eq!(rows[2].title(), "Ports");
        assert!(!rows[2].checked);
    });
    work.click("menu-row-0-2");
    assert!(work.bounds(PORTS).is_some());
    let written = fs::read_to_string(path).unwrap();
    assert!(
        settings::load(&Settings::default(), Some(&written))
            .unwrap()
            .status_bar_items_ports
    );
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn the_hidden_keep_awake_checkbox_shows_the_current_assertion(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(dir.path(), cx);
    work.update(|view, _, cx| {
        view.apply_settings(
            Ok(Settings {
                keep_awake_mode: Mode::On,
                status_bar_items_keep_awake: false,
                ..Settings::default()
            }),
            cx,
        );
    });
    resize(&mut work, 1440.);
    right_click(&mut work, "statusbar");
    work.read(|view, _| {
        let row = &view.menu.as_ref().unwrap().state.levels[0].rows[0];
        assert_eq!((row.checked, row.annotation), (false, Some("On")));
    });

    work.update(|view, _, cx| {
        view.clear_menu(cx);
        view.runs
            .model
            .start(
                Identity::Saved("Server".into()),
                "Server",
                Target::Command {
                    line: "true".into(),
                    cwd: dir.path().into(),
                },
                cx.background_executor().now(),
            )
            .unwrap();
        view.apply_settings(
            Ok(Settings {
                keep_awake_mode: Mode::WhileRunning,
                status_bar_items_keep_awake: false,
                ..Settings::default()
            }),
            cx,
        );
    });
    work.settle();
    right_click(&mut work, "statusbar");
    work.read(|view, _| {
        let row = &view.menu.as_ref().unwrap().state.levels[0].rows[0];
        assert_eq!((row.checked, row.annotation), (false, Some("Active")));
    });
}

fn terminals_tooltip(work: &Workbench) -> Option<Content> {
    work.read(|view, _| view.tooltips.content_for(TERMINALS))
}

#[gpui::test]
fn terminals_counts_starting_and_running_runs_excluding_watcher_consoles(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(dir.path(), cx);
    work.update(|view, _, cx| {
        for (name, state, console_only) in [
            ("Starting", State::Starting, false),
            ("Running", State::Running, false),
            ("Exited", State::Exited(ExitStatus::Code(0)), false),
            ("Watcher", State::Running, true),
        ] {
            let id = view
                .runs
                .model
                .start(
                    Identity::Saved(name.into()),
                    name,
                    Target::Command {
                        line: "true".into(),
                        cwd: dir.path().into(),
                    },
                    Instant::now(),
                )
                .unwrap();
            let run = view.runs.model.get_mut(id).unwrap();
            run.state = state;
            run.console_only = console_only;
        }
        cx.notify();
    });
    resize(&mut work, 1440.);
    assert_eq!(
        terminals_tooltip(&work),
        Some(Content::Text("Terminal — 0 live · Run — 2 running".into())),
    );
    assert!(work.bounds(TERMINALS_COUNT).is_some());
}

#[gpui::test]
fn an_exited_shell_stops_counting_without_closing_its_tab(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let ready = dir.path().join("shell-ready");
    let mut work = Workbench::new(dir.path(), cx);
    resize(&mut work, 1440.);
    work.update(|view, window, cx| {
        view.terminal_environment = Environment {
            shell: "/bin/sh".into(),
            args: vec![
                "-c".into(),
                "/bin/stty -echo; printf ready > \"$1\"; read -r command; [ \"$command\" = exit ]"
                    .into(),
                "status-items-test".into(),
                ready.clone().into(),
            ],
            env: Vec::new(),
        };
        view.new_shell_session(window, cx);
    });
    work.until("shell did not start and appear in the status bar", |work| {
        ready.exists()
            && terminals_tooltip(work)
                == Some(Content::Text("Terminal — 1 live · Run — 0 running".into()))
    });
    assert!(work.bounds(TERMINALS_COUNT).is_some());
    work.read(|view, cx| {
        let panel = view.terminal.as_ref().unwrap().read(cx);
        let [(title, group)] = panel.live().collect::<Vec<_>>().try_into().unwrap();
        assert_eq!(title, "sh");
        assert!(group > 0);
        panel.sessions[0].write(b"exit\n".to_vec());
    });
    work.until("shell exit did not update the status bar", |work| {
        terminals_tooltip(work) == Some(Content::Text("Terminal — 0 live · Run — 0 running".into()))
    });
    assert!(work.bounds(TERMINALS).is_some());
    assert!(work.bounds(TERMINALS_COUNT).is_none());
    work.read(|view, cx| {
        let panel = view.terminal.as_ref().unwrap().read(cx);
        assert_eq!(panel.sessions.len(), 1);
        assert!(panel.live().next().is_none());
    });
}

#[gpui::test]
fn the_terminals_menu_shows_and_focuses_each_dock(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(dir.path(), cx);
    work.update(|view, _, _| {
        view.terminal_environment = Environment {
            shell: "/bin/sh".into(),
            args: vec!["-i".into()],
            env: vec![("ENV".into(), "/dev/null".into())],
        };
    });
    resize(&mut work, 1440.);
    assert!(work.bounds(TERMINALS_COUNT).is_none());
    work.click(TERMINALS);
    work.read(|view, _| {
        let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
        assert!(
            rows.iter()
                .map(|row| row.title())
                .eq(["Terminal — 0 live", "Run — 0 running"])
        );
    });
    work.click("menu-row-0-0");
    work.read(|view, cx| {
        assert!(view.tool_window_focused(ToolWindowId::Terminal));
        assert_eq!(view.terminal.as_ref().unwrap().read(cx).live().count(), 1);
    });
    work.click(TERMINALS);
    work.click("menu-row-0-1");
    work.read(|view, _| assert!(view.tool_window_focused(ToolWindowId::Run)));
}
