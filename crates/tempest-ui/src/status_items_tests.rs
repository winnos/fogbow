use std::{fs, time::Instant};

use gpui::{Bounds, Modifiers, MouseButton, Pixels, TestAppContext, size};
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
        status_items::{Fit, Item, Slots, count_label, enabled, fit, keep_awake_tooltip},
        tooltip::Content,
    },
    status_items::{AGENT_CHAT, OVERFLOW},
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
            Item::BackgroundTasks,
            Item::AgentChat,
        ]
    );
    let settings = Settings {
        status_bar_items_keep_awake: false,
        status_bar_items_ports: false,
        ..Settings::default()
    };
    assert_eq!(
        enabled(&settings),
        [Item::Terminals, Item::BackgroundTasks, Item::AgentChat]
    );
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
    assert!(work.bounds(OVERFLOW).is_none());
}

#[test]
fn fitting_status_items_obeys_each_collapse_boundary() {
    use Item::{AgentChat, BackgroundTasks, KeepAwake, Ports, Terminals};
    let slots = Slots {
        icon: 24.,
        count: 44.,
    };
    let without_agent = [KeepAwake, Terminals, Ports, BackgroundTasks];
    for (available, visible, hidden) in [
        (156., without_agent.as_slice(), [].as_slice()),
        (155.5, &[KeepAwake, Ports, BackgroundTasks], &[Terminals]),
        (136., &[KeepAwake, Ports, BackgroundTasks], &[Terminals]),
        (135.5, &[KeepAwake, Ports], &[Terminals, BackgroundTasks]),
        (92., &[KeepAwake, Ports], &[Terminals, BackgroundTasks]),
        (91.5, &[KeepAwake], &[Terminals, Ports, BackgroundTasks]),
        (48., &[KeepAwake], &[Terminals, Ports, BackgroundTasks]),
        (47.5, &[], without_agent.as_slice()),
        (24., &[], without_agent.as_slice()),
        (23.5, &[], &[]),
        (0., &[], &[]),
    ] {
        assert_eq!(
            fit(available, &without_agent, slots),
            Fit {
                visible: visible.to_vec(),
                hidden: hidden.to_vec()
            },
            "{available} pixels",
        );
    }
    assert_eq!(fit(200., &Item::ALL, slots).visible, Item::ALL);
    assert_eq!(fit(199.5, &Item::ALL, slots).hidden, [Terminals]);
    assert_eq!(
        fit(68., &Item::ALL, slots),
        Fit {
            visible: vec![AgentChat],
            hidden: without_agent.to_vec(),
        }
    );
    assert_eq!(fit(67.5, &Item::ALL, slots).hidden, Item::ALL);
    assert_eq!(fit(24., &[Ports], slots).hidden, [Ports]);
    assert_eq!(fit(24., &[KeepAwake], slots).visible, [KeepAwake]);
    assert!(fit(100., &[], slots).hidden.is_empty());
}

fn set_items_visible(work: &mut Workbench, visible: bool) {
    work.update(|view, _, cx| {
        view.settings.status_bar_items_keep_awake = visible;
        view.settings.status_bar_items_terminals = visible;
        view.settings.status_bar_items_ports = visible;
        view.settings.status_bar_items_background_tasks = visible;
        view.settings.status_bar_items_agent_chat = visible;
        cx.notify();
    });
    work.settle();
}

const EXISTING_SEGMENTS: &[(&str, bool)] = &[
    ("language-server-status", false),
    ("selection-cap-note", true),
    ("config-error", true),
    ("tree-import-notice", true),
    ("save-actions-running", true),
    ("save-actions-warning", true),
    ("quality-status", true),
    ("test-subject-status", true),
    ("bookmark-status", true),
    ("debug-status", true),
    ("status-line-ending", false),
    ("status-encoding", false),
    ("status-indentation", false),
    ("status-read-only", false),
    ("status-schema", false),
    ("web-server-status", false),
    ("file-watchers-status", false),
    ("status-column", false),
    ("large-file-status", false),
    ("highlighting-level", false),
    ("power-save-indicator", false),
    ("caret-position", false),
    ("vcs-sync-status", true),
    ("untracked-status-note", true),
];

fn segment_bounds(work: &mut Workbench) -> Vec<(&'static str, bool, Bounds<Pixels>)> {
    let mut segments = EXISTING_SEGMENTS
        .iter()
        .filter_map(|&(selector, shrinks)| {
            work.bounds(selector)
                .map(|bounds| (selector, shrinks, bounds))
        })
        .collect::<Vec<_>>();
    segments.sort_by(|a, b| f32::from(a.2.left()).total_cmp(&f32::from(b.2.left())));
    segments
}

#[gpui::test]
fn existing_segments_keep_their_bounds_beside_the_cluster(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(dir.path(), cx);
    let json = work.write("note.json", "{\"enabled\": true}\n");
    let css = work.write("style.css", ".item { color: red }\n");
    let javascript = work.write("note.js", "const enabled = true;\n");
    for width in [1440., 900., 640., 480., 360.] {
        let web = width >= 640.;
        let all_indicators = width >= 900.;
        // The schema and configuration notices already exceed the 360 px baseline.
        let has_notice = width > 360.;
        work.open(if web {
            &css
        } else if has_notice {
            &json
        } else {
            &javascript
        });
        work.update(|view, _, cx| {
            view.lsp_status.typescript = Some(("5.9".into(), String::new()));
            view.settings_error = has_notice.then(|| {
                tempest_project::jsonc::ConfigError::at(
                    "settings.json",
                    "",
                    0,
                    "Long error message ".repeat(100),
                )
            });
            view.file_watchers.state.config_error = all_indicators.then(|| "Invalid rule".into());
            view.set_power_save(all_indicators, cx);
            cx.notify();
        });
        resize(&mut work, width);
        set_items_visible(&mut work, false);
        let baseline = segment_bounds(&mut work);
        assert!(work.bounds(CLUSTER).is_none());
        set_items_visible(&mut work, true);
        let with_items = segment_bounds(&mut work);
        assert_eq!(work.bounds("config-error").is_some(), has_notice);
        assert!(work.bounds("caret-position").is_some());
        if !web {
            assert!(work.bounds("highlighting-level").is_some());
        }
        if web {
            assert!(work.bounds("web-server-status").is_some());
        }
        if all_indicators {
            assert!(work.bounds("file-watchers-status").is_some());
            assert!(work.bounds("power-save-indicator").is_some());
        }
        assert!(
            baseline
                .iter()
                .map(|entry| entry.0)
                .eq(with_items.iter().map(|entry| entry.0))
        );
        let bar = work.bounds("statusbar").unwrap();
        let cluster = work.bounds(CLUSTER).unwrap();
        let renders = [KEEP_AWAKE, TERMINALS, PORTS, BACKGROUND_TASKS, OVERFLOW]
            .into_iter()
            .any(|selector| work.bounds(selector).is_some());
        if !renders {
            assert_eq!(cluster.size.width, Pixels::ZERO, "empty cluster at {width}");
        }
        for ((selector, shrinks, original), (_, _, current)) in baseline.into_iter().zip(with_items)
        {
            assert!(
                current.left() >= bar.left() && current.right() <= bar.right(),
                "{selector} leaves the bar at {width}: disabled {original:?}, enabled {current:?}"
            );
            assert!(
                current.right() <= cluster.left(),
                "{selector} overlaps the cluster at {width}"
            );
            if shrinks {
                assert!(
                    (f32::from(original.size.width - current.size.width)).abs() <= 0.5,
                    "{selector} changed width at {width}: {original:?} -> {current:?}"
                );
            } else {
                assert_eq!(
                    original.size, current.size,
                    "{selector} changed size at {width}"
                );
            }
            if !renders {
                assert_eq!(
                    original, current,
                    "{selector} moved while the cluster is empty at {width}"
                );
            }
        }
    }
}

#[gpui::test]
fn the_overflow_chip_opens_each_hidden_items_own_controls(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(dir.path(), cx);
    let text = work.write("note.txt", "first line\n");
    work.open(&text);
    let chip_only = (360..=1100).step_by(4).any(|width| {
        resize(&mut work, width as f32);
        work.bounds(OVERFLOW).is_some() && work.bounds(KEEP_AWAKE).is_none()
    });
    assert!(chip_only, "the four items never collapsed into the chip");
    let chip = work.bounds(OVERFLOW).unwrap();
    for (index, selector) in [
        ("menu-row-0-0", "menu-row-0-2"),
        ("menu-row-0-1", "menu-row-0-1"),
        ("menu-row-0-2", "status-popover"),
        ("menu-row-0-3", "No background tasks"),
    ] {
        work.click(OVERFLOW);
        work.read(|view, _| {
            let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
            assert!(rows.iter().map(|row| row.title()).eq([
                "Keep Awake",
                "Terminals — 0",
                "Ports — 0",
                "Background Tasks — 0",
            ]));
        });
        work.click(index);
        assert!(work.bounds(selector).is_some(), "missing {selector}");
        if let Some(panel) = work.bounds("status-popover") {
            assert!(panel.bottom() <= chip.top());
        }
        work.update(|view, _, cx| {
            view.clear_menu(cx);
            view.close_status_popover(cx);
        });
        work.settle();
    }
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
            ("Agent Chat", true),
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

#[gpui::test]
fn hiding_every_item_survives_a_reload_and_the_status_bar_menu_restores_one(
    cx: &mut TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(dir.path(), cx);
    work.update(|view, _, _| view.config_directory = Some(config.path().into()));
    resize(&mut work, 1440.);
    for row in [
        "menu-row-0-0",
        "menu-row-0-1",
        "menu-row-0-2",
        "menu-row-0-3",
        "menu-row-0-4",
    ] {
        right_click(&mut work, "statusbar");
        work.click(row);
    }
    assert!(work.bounds(CLUSTER).is_none());

    let mut reloaded = Workbench::new(dir.path(), cx);
    reloaded.update(|view, _, cx| {
        view.config_directory = Some(config.path().into());
        view.apply_configuration(
            (
                Some(crate::foundation::read_settings(config.path())),
                None,
                None,
            ),
            cx,
        );
    });
    resize(&mut reloaded, 1440.);
    reloaded.read(|view, _| {
        assert!(view.settings_error.is_none());
        assert!(enabled(&view.settings).is_empty());
    });
    assert!(reloaded.bounds(CLUSTER).is_none());
    for selector in [KEEP_AWAKE, TERMINALS, PORTS, BACKGROUND_TASKS, OVERFLOW] {
        assert!(reloaded.bounds(selector).is_none(), "{selector}");
    }

    right_click(&mut reloaded, "statusbar");
    reloaded.read(|view, _| {
        let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
        assert!(rows.iter().all(|row| !row.checked));
    });
    reloaded.click("menu-row-0-3");
    assert!(reloaded.bounds(BACKGROUND_TASKS).is_some());
    assert!(reloaded.bounds(PORTS).is_none());
    let written = fs::read_to_string(config.path().join("settings.json")).unwrap();
    let settings = settings::load(&Settings::default(), Some(&written)).unwrap();
    assert_eq!(enabled(&settings), [Item::BackgroundTasks]);
}

#[gpui::test]
fn opening_quick_open_closes_the_status_popover(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(dir.path(), cx);
    resize(&mut work, 1440.);
    work.click(BACKGROUND_TASKS);
    assert!(work.bounds("status-popover").is_some());

    work.keys("cmd-p");
    work.read(|view, _| assert!(view.popup.is_some()));
    assert!(work.bounds("status-popover").is_none());

    work.keys("escape");
    work.read(|view, _| assert!(view.popup.is_none()));
}

#[gpui::test]
fn agent_chat_status_tracks_hidden_turns_and_opens_the_dock(cx: &mut TestAppContext) {
    use tempest_agent::event::{AgentEvent, ToolKind, TurnEnd};

    let dir = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(dir.path(), cx);
    work.update(|view, _, _| view.config_directory = Some(config.path().into()));
    resize(&mut work, 1440.);
    assert!(work.bounds(AGENT_CHAT).is_none());

    let first = work.update(|view, window, cx| {
        view.apply_agent_chat_events(
            [AgentEvent::SessionReady {
                session_id: "sess-fixture-0001".into(),
                can_load: true,
            }],
            window,
            cx,
        );
        view.agent_chat.active.id.clone()
    });
    work.visual
        .update(|window, app| window.simulate_next_frame(app));
    work.settle();
    assert!(work.bounds(AGENT_CHAT).is_some());
    work.read(|view, cx| {
        let status = view.agent_chat_status().unwrap();
        let a = cx.global::<ThemeAdapter>();
        assert_eq!(status.label, "Claude Code · idle");
        assert_eq!(
            status.tint(a),
            crate::theme_adapter::color(a.theme.color.text_secondary)
        );
        assert!(!view.dock.showing(ToolWindowId::AgentChat));
    });

    work.update(|view, window, cx| {
        let chat = &mut view.agent_chat.active;
        assert!(chat.conversation.begin_turn("Prompt".into(), Vec::new()));
        view.apply_agent_chat_events(
            [AgentEvent::PermissionRequest {
                request_id: "approval-fixture".into(),
                tool: ToolKind::Run,
                title: "Run".into(),
                detail: None,
                edit: None,
            }],
            window,
            cx,
        );
    });
    work.settle();
    work.read(|view, cx| {
        let status = view.agent_chat_status().unwrap();
        let a = cx.global::<ThemeAdapter>();
        assert_eq!(status.label, "Claude Code · working");
        assert_eq!(
            status.tint(a),
            crate::theme_adapter::color(a.theme.color.status_busy)
        );
    });

    work.visual
        .simulate_visibility_change(gpui::WindowVisibility::Hidden);
    work.update(|view, window, cx| {
        let panel = &mut view.agent_chat;
        let old = std::mem::replace(
            &mut panel.active,
            crate::agent_chat_sessions::Chat::new(tempest_agent::preset::AgentId::Gemini),
        );
        panel.sessions.parked.insert(old.id.clone(), old);
        assert!(
            panel
                .active
                .conversation
                .begin_turn("Second".into(), Vec::new())
        );
        view.apply_agent_chat_events(
            [AgentEvent::SessionReady {
                session_id: "sess-fixture-0002".into(),
                can_load: false,
            }],
            window,
            cx,
        );
    });
    work.read(|view, _| assert_eq!(view.agent_chat_status().unwrap().label, "2 agents working"));
    work.update(|view, window, cx| {
        let done = AgentEvent::TurnEnd(TurnEnd::EndTurn);
        view.apply_agent_chat_events_for(&first, [done.clone()], window, cx);
        view.apply_agent_chat_events([done], window, cx);
    });
    work.read(|view, _| assert_eq!(view.agent_chat_status().unwrap().working, 0));
    work.visual
        .simulate_visibility_change(gpui::WindowVisibility::Visible);
    work.visual
        .update(|window, app| window.simulate_next_frame(app));
    work.settle();
    work.click(AGENT_CHAT);
    work.read(|view, _| {
        assert!(view.dock.showing(ToolWindowId::AgentChat));
        assert!(view.tool_window_focused(ToolWindowId::AgentChat));
    });
    right_click(&mut work, "statusbar");
    work.click("menu-row-0-4");
    assert!(work.bounds(AGENT_CHAT).is_none());
    let written = fs::read_to_string(config.path().join("settings.json")).unwrap();
    let settings = settings::load(&Settings::default(), Some(&written)).unwrap();
    assert!(!settings.status_bar_items_agent_chat);
}
