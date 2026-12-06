use std::{collections::BTreeMap, net::IpAddr};

use tempest_process::ports::{Listener, MAX_LISTENERS};

use crate::state::{
    ports::{Decision, Root, Row, Scheduler, Source, Trigger, merge, replace_rows},
    runs::RunId,
    url_scan::listener_browser_url,
};

fn socket(pid: u32, port: u16, address: &str) -> Listener {
    Listener {
        pid,
        port,
        address: address.parse().unwrap(),
        name: format!("process-{pid}"),
    }
}

#[test]
fn rows_fold_by_port_sort_and_choose_a_matching_run_url() {
    let run = Root {
        pid: 1,
        source: Source::Run(RunId(8)),
        url: Some("http://localhost:5173/ready?q=yes".into()),
    };
    let terminal = Root {
        pid: 3,
        source: Source::Terminal,
        url: None,
    };
    let rows = merge(
        vec![
            socket(3, 5173, "::1"),
            socket(3, 5173, "::1"),
            socket(2, 5173, "127.0.0.1"),
            socket(1, 3000, "127.0.0.1"),
            socket(999, 1, "127.0.0.1"),
        ],
        &BTreeMap::from([(1, &run), (2, &run), (3, &terminal)]),
    );
    assert_eq!(
        rows.iter().map(|row| row.port).collect::<Vec<_>>(),
        [3000, 5173]
    );
    assert_eq!(rows[0].url, "http://localhost:3000");
    assert_eq!(rows[1].url, "http://localhost:5173/ready?q=yes");
    assert_eq!(rows[1].pid, 2);
    assert_eq!(rows[1].root_pid, 1);
    assert_eq!(rows[1].source, Source::Run(RunId(8)));
    assert_eq!(
        rows[1].addresses,
        ["127.0.0.1", "::1"].map(|address| address.parse::<IpAddr>().unwrap())
    );
}

#[test]
fn port_urls_use_only_printed_hosts_matching_the_listener_policy() {
    for (address, printed, expected) in [
        (
            "127.0.0.1",
            "http://staging.example.com:8080/proxy",
            "http://localhost:8080",
        ),
        (
            "192.0.2.10",
            "http://192.0.2.11:8080/proxy",
            "http://192.0.2.10:8080",
        ),
        (
            "192.0.2.10",
            "https://192.0.2.10:8080/ready",
            "https://192.0.2.10:8080/ready",
        ),
        (
            "2001:db8::1",
            "https://[2001:0db8::1]:8080/ready",
            "https://[2001:0db8::1]:8080/ready",
        ),
        (
            "0.0.0.0",
            "http://0.0.0.0:8080/ready",
            "http://0.0.0.0:8080/ready",
        ),
        ("::", "http://[::]:8080/ready", "http://[::]:8080/ready"),
        (
            "192.0.2.10",
            "http://0.0.0.0:8080/proxy",
            "http://192.0.2.10:8080",
        ),
        (
            "127.0.0.2",
            "https://127.0.0.2:8080/ready",
            "https://127.0.0.2:8080/ready",
        ),
        (
            "::1",
            "http://localhost:8080@staging.example.com/ready",
            "http://localhost:8080",
        ),
    ] {
        let root = Root {
            pid: 1,
            source: Source::Run(RunId(8)),
            url: Some(printed.into()),
        };
        let rows = merge(
            vec![socket(1, 8080, address)],
            &BTreeMap::from([(1, &root)]),
        );
        assert_eq!(rows[0].url, expected, "{address}, {printed}");
    }
}

#[test]
fn port_urls_reject_printed_loopback_hosts_for_specific_non_loopback_listeners() {
    let urls = [
        "http://localhost:8080",
        "http://127.0.0.1:8080",
        "http://[::1]:8080",
    ]
    .map(|printed| {
        let root = Root {
            pid: 1,
            source: Source::Run(RunId(8)),
            url: Some(printed.into()),
        };
        let rows = merge(
            vec![socket(1, 8080, "192.0.2.10")],
            &BTreeMap::from([(1, &root)]),
        );
        rows.into_iter().next().unwrap().url
    });
    assert_eq!(urls, ["http://192.0.2.10:8080"; 3]);
}

#[test]
fn port_urls_keep_printed_paths_across_unspecified_address_families() {
    let urls = [
        ("::", "http://0.0.0.0:3000/docs"),
        ("0.0.0.0", "http://[::]:3000/docs"),
    ]
    .map(|(address, printed)| {
        let root = Root {
            pid: 1,
            source: Source::Run(RunId(8)),
            url: Some(printed.into()),
        };
        let rows = merge(
            vec![socket(1, 3000, address)],
            &BTreeMap::from([(1, &root)]),
        );
        listener_browser_url(&rows[0].url).unwrap().into_owned()
    });
    assert_eq!(urls, ["http://localhost:3000/docs"; 2]);
}

#[test]
fn port_urls_fall_back_to_the_bound_address() {
    let root = Root {
        pid: 1,
        source: Source::Terminal,
        url: None,
    };
    for (address, expected) in [
        ("192.0.2.10", "http://192.0.2.10:8080"),
        ("2001:db8::1", "http://[2001:db8::1]:8080"),
        ("127.0.0.1", "http://localhost:8080"),
        ("::1", "http://localhost:8080"),
        ("0.0.0.0", "http://localhost:8080"),
        ("::", "http://localhost:8080"),
    ] {
        let rows = merge(
            vec![socket(1, 8080, address)],
            &BTreeMap::from([(1, &root)]),
        );
        assert_eq!(rows[0].url, expected, "{address}");
    }
}

#[test]
fn row_updates_report_only_differences_and_keep_the_lowest_200_ports() {
    let root = Root {
        pid: 1,
        source: Source::Debugger,
        url: None,
    };
    let results = || {
        merge(
            (1..=250)
                .rev()
                .map(|port| socket(1, port, "127.0.0.1"))
                .collect(),
            &BTreeMap::from([(1, &root)]),
        )
    };
    let mut rows: Vec<Row> = Vec::new();
    assert!(replace_rows(&mut rows, results()));
    assert_eq!(rows.len(), MAX_LISTENERS);
    assert_eq!(rows.last().unwrap().port, 200);
    assert!(!replace_rows(&mut rows, results()));
    assert!(replace_rows(&mut rows, Vec::new()));
}

#[test]
fn scheduler_coalesces_triggers_until_the_scan_completes() {
    let mut scheduler = Scheduler::default();
    assert!(!scheduler.should_poll(false));
    assert_eq!(scheduler.request(Trigger::Timer, false), Decision::Skip);
    assert_eq!(
        scheduler.request(Trigger::RootsChanged, true),
        Decision::Start
    );
    assert!(!scheduler.should_poll(true));
    for _ in 0..5 {
        assert_eq!(
            scheduler.request(Trigger::RootsChanged, true),
            Decision::Coalesce
        );
    }
    assert_eq!(scheduler.finish(), Some(Trigger::RootsChanged));
    assert_eq!(
        scheduler.request(Trigger::RootsChanged, true),
        Decision::Start
    );
    assert_eq!(scheduler.finish(), None);
    assert!(scheduler.should_poll(true));
}

#[test]
fn power_save_rejects_automatic_triggers_and_preserves_one_manual_follow_up() {
    let mut scheduler = Scheduler::default();
    assert_eq!(
        scheduler.request(Trigger::RootsChanged, true),
        Decision::Start
    );
    assert_eq!(scheduler.request(Trigger::Timer, true), Decision::Coalesce);
    assert!(scheduler.set_power_save(true));
    for trigger in [Trigger::RootsChanged, Trigger::Timer] {
        assert_eq!(scheduler.request(trigger, true), Decision::Skip);
    }
    assert_eq!(scheduler.finish(), None);
    assert_eq!(scheduler.scans_started, 1);
    assert!(!scheduler.should_poll(true));
    assert_eq!(scheduler.request(Trigger::Popover, true), Decision::Start);
    assert_eq!(
        scheduler.request(Trigger::Popover, true),
        Decision::Coalesce
    );
    assert!(scheduler.set_power_save(false));
    assert_eq!(
        scheduler.request(Trigger::RootsChanged, true),
        Decision::Coalesce
    );
    assert_eq!(scheduler.finish(), Some(Trigger::Popover));
    assert_eq!(scheduler.scans_started, 2);
}

#[gpui::test]
fn ports_popover_shows_an_empty_state_and_builds_only_the_visible_rows(
    cx: &mut gpui::TestAppContext,
) {
    use crate::{ports::EMPTY, refactor_test_support::Workbench, status_items::PORTS};

    let dir = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(dir.path(), cx);
    work.click(PORTS);
    assert!(work.bounds(EMPTY).is_some());
    assert!(work.bounds("status-popover").unwrap().bottom() < work.bounds(PORTS).unwrap().top());
    work.update(|view, _, cx| {
        let root = Root {
            pid: 1,
            source: Source::Tests,
            url: None,
        };
        view.status_items.ports.rows = merge(
            (1..=200)
                .rev()
                .map(|port| socket(1, port, "127.0.0.1"))
                .collect(),
            &BTreeMap::from([(1, &root)]),
        );
        view.status_items.ports.rows_built = 0;
        cx.notify();
    });
    work.settle();
    work.read(|view, _| {
        let host = &view.status_items.ports;
        assert_eq!(host.rows.len(), 200);
        assert_eq!(host.rows[0].port, 1);
        assert_eq!(host.rows[199].port, 200);
        assert!(
            (1..200).contains(&host.rows_built),
            "built {} rows",
            host.rows_built
        );
    });
    assert!(work.bounds("ports-row-0").is_some());
    assert!(work.bounds("ports-row-199").is_none());
    work.keys("escape");
    assert!(work.bounds("status-popover").is_none());
    work.click(PORTS);
    assert!(work.bounds(EMPTY).is_some());
    work.click("statusbar");
    assert!(work.bounds("status-popover").is_none());
}

#[gpui::test]
fn open_in_browser_uses_the_specific_interface_url(cx: &mut gpui::TestAppContext) {
    use crate::{refactor_test_support::Workbench, status_items::PORTS};

    let dir = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(dir.path(), cx);
    work.click(PORTS);
    work.update(|view, _, cx| {
        let root = Root {
            pid: 1,
            source: Source::Run(RunId(8)),
            url: Some("http://[::]:8081/ready".into()),
        };
        view.status_items.ports.rows = merge(
            vec![socket(1, 8080, "2001:db8::1"), socket(1, 8081, "::")],
            &BTreeMap::from([(1, &root)]),
        );
        cx.notify();
    });
    work.settle();
    work.click("ports-open-0");
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("http://[2001:db8::1]:8080")
    );
    work.click("ports-open-1");
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("http://localhost:8081/ready")
    );
}

#[cfg(target_os = "macos")]
mod macos {
    use std::{
        io::{BufRead, BufReader},
        net::{Ipv4Addr, TcpListener},
    };

    use gpui::{TestAppContext, VisualTestContext, size};
    use tempest_process::{ChildPid, SpawnStdin, Spec, spawn_clean};

    use crate::{
        refactor_test_support::Workbench,
        run_tests,
        state::{dock::ToolWindowId, ports::Source, runs::State, tooltip::Content},
        status_items::PORTS,
        terminal::Environment,
        theme_adapter::length,
    };

    const FIXTURE: &str = "TEMPEST_UI_PORTS_FIXTURE";
    const COUNT: &str = "status-item-ports-count";
    const FIXTURE_ARGS: [&str; 3] = [
        "--exact",
        "ports::tests::macos::listener_fixture",
        "--nocapture",
    ];

    struct ListenerChild(Option<ChildPid>, u16);

    impl Drop for ListenerChild {
        fn drop(&mut self) {
            if let Some(child) = self.0.take() {
                child.kill_group();
                let _ = child.wait();
            }
        }
    }

    impl ListenerChild {
        fn start() -> Self {
            let child = spawn_clean(
                &Spec {
                    program: std::env::current_exe().unwrap(),
                    args: FIXTURE_ARGS.map(Into::into).into(),
                    cwd: std::env::temp_dir(),
                    env: vec![(FIXTURE.into(), "1".into())],
                    env_remove: Vec::new(),
                },
                SpawnStdin::Null,
            )
            .unwrap();
            let mut fixture = Self(Some(child.pid), 0);
            let mut output = BufReader::new(std::fs::File::from(child.stdout));
            let mut line = String::new();
            loop {
                line.clear();
                assert_ne!(
                    output.read_line(&mut line).unwrap(),
                    0,
                    "missing listener port"
                );
                if let Some(port) = line.trim().strip_prefix("Listening on ") {
                    fixture.1 = port.parse().unwrap();
                    return fixture;
                }
            }
        }

        fn register(&self, work: &mut Workbench) {
            work.update(|view, _, cx| {
                view.status_items
                    .ports
                    .test_roots
                    .push(self.0.as_ref().unwrap().id());
                cx.notify();
            });
            work.settle();
        }
    }

    #[test]
    fn listener_fixture() {
        if std::env::var_os(FIXTURE).is_none() {
            return;
        }
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        println!("\nListening on {port}");
        println!("Local: http://localhost:{port}/from-run");
        loop {
            std::thread::park();
        }
    }

    #[gpui::test]
    fn ports_count_tracks_a_live_child_and_stops_polling_after_exit(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let mut work = Workbench::new(dir.path(), cx);
        work.visual
            .simulate_resize(size(length(1440.), length(900.)));
        work.settle();
        assert!(work.bounds(PORTS).is_some());
        assert!(work.bounds(COUNT).is_none());
        assert!(work.read(|view, _| view.status_items.ports.timer.is_none()));

        let child = ListenerChild::start();
        child.register(&mut work);
        work.read(|view, _| {
            assert_eq!(view.status_items.ports.rows.len(), 1);
            assert_eq!(view.status_items.ports.rows[0].port, child.1);
            assert!(view.status_items.ports.timer.is_some());
            assert_eq!(
                view.tooltips.content_for(PORTS),
                Some(Content::Text("Ports — 1 listening".into()))
            );
        });
        assert!(work.bounds(COUNT).is_some());

        drop(child);
        work.visual
            .executor()
            .advance_clock(super::super::POLL_INTERVAL);
        work.settle();
        assert!(work.bounds(COUNT).is_none());
        work.read(|view, _| {
            assert!(view.status_items.ports.rows.is_empty());
            assert!(view.status_items.ports.timer.is_none());
        });
    }

    #[gpui::test]
    fn power_save_pauses_ports_until_the_popover_opens_or_power_save_ends(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let mut work = Workbench::new(dir.path(), cx);
        work.update(|view, _, cx| view.set_power_save(true, cx));
        let first = ListenerChild::start();
        first.register(&mut work);
        let clock = work.visual.executor().clone();
        clock.advance_clock(std::time::Duration::from_secs(6));
        work.settle();
        work.read(|view, _| {
            assert_eq!(view.status_items.ports.scans_started(), 0);
            assert!(view.status_items.ports.timer.is_none());
        });
        work.click(PORTS);
        work.read(|view, _| {
            assert_eq!(view.status_items.ports.scans_started(), 1);
            assert_eq!(view.status_items.ports.rows[0].port, first.1);
        });
        work.keys("escape");
        assert!(work.bounds(COUNT).is_some());
        let previous_port = first.1;
        drop(first);
        let second = ListenerChild::start();
        second.register(&mut work);
        clock.advance_clock(std::time::Duration::from_secs(6));
        work.settle();
        work.read(|view, _| {
            assert_eq!(view.status_items.ports.scans_started(), 1);
            assert_eq!(view.status_items.ports.rows.len(), 1);
            assert_eq!(view.status_items.ports.rows[0].port, previous_port);
            assert_eq!(
                view.tooltips.content_for(PORTS),
                Some(Content::Text("Port scan paused in Power Save".into()))
            );
        });
        work.update(|view, _, cx| view.set_power_save(false, cx));
        work.settle();
        work.read(|view, _| {
            assert_eq!(view.status_items.ports.scans_started(), 2);
            assert_eq!(view.status_items.ports.rows[0].port, second.1);
            assert!(view.status_items.ports.timer.is_some());
        });
        work.update(|view, _, cx| view.set_power_save(true, cx));
        clock.advance_clock(std::time::Duration::from_secs(6));
        work.settle();
        work.read(|view, _| {
            assert_eq!(view.status_items.ports.scans_started(), 2);
            assert!(view.status_items.ports.timer.is_none());
        });
    }

    fn click(visual: &mut VisualTestContext, selector: &'static str) {
        let bounds = visual
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("missing {selector}"));
        crate::git_gutter_tests::click(visual, bounds.center());
        visual.run_until_parked();
    }

    #[gpui::test]
    fn ports_popover_routes_browser_copy_focus_and_stop_to_the_selected_source(
        cx: &mut TestAppContext,
    ) {
        let other_listener = ListenerChild::start();
        let fixture = run_tests::Fixture::new(cx, true);
        let executable = std::env::current_exe().unwrap();
        let executable = executable.to_str().unwrap().replace('\'', "'\\''");
        fixture.manager(&format!(
            "if [ \"$2\" = test ]; then exec /bin/sleep 60; fi\n\
             trap '' TERM\nexec /usr/bin/env {FIXTURE}=1 '{executable}' {}",
            FIXTURE_ARGS.join(" ")
        ));
        let id = fixture.start("build", cx).unwrap();
        let other_run = fixture.start("test", cx).unwrap();
        let view = fixture.view(cx);
        view.update(cx, |view, cx| {
            view.status_items
                .ports
                .test_roots
                .push(other_listener.0.as_ref().unwrap().id());
            cx.notify();
        });
        run_tests::wait(cx, |cx| {
            view.read_with(cx, |view, _| {
                view.status_items.ports.rows.len() == 2
                    && view
                        .status_items
                        .ports
                        .rows
                        .iter()
                        .any(|row| row.source == Source::Run(id) && row.url.ends_with("/from-run"))
            })
        });
        let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
        visual.simulate_resize(size(length(1440.), length(900.)));
        visual.run_until_parked();
        let (run, url) = view.read_with(cx, |view, _| {
            let rows = &view.status_items.ports.rows;
            assert!(rows[0].port < rows[1].port);
            let run = rows
                .iter()
                .position(|row| row.source == Source::Run(id))
                .unwrap();
            (run, rows[run].url.clone())
        });
        let stop = ["ports-stop-0", "ports-stop-1"];
        let open = ["ports-open-0", "ports-open-1"];
        let first = ["ports-row-0", "ports-row-1"];
        click(&mut visual, PORTS);
        assert!(visual.debug_bounds(first[run]).is_some());
        assert!(visual.debug_bounds(stop[run]).is_some());
        assert!(visual.debug_bounds(stop[1 - run]).is_none());
        click(&mut visual, open[run]);
        assert_eq!(cx.opened_url().as_deref(), Some(url.as_str()));
        click(&mut visual, open[1 - run]);
        assert_eq!(
            cx.opened_url(),
            Some(format!("http://localhost:{}", other_listener.1))
        );
        click(&mut visual, ["ports-copy-0", "ports-copy-1"][run]);
        assert_eq!(
            cx.update(|cx| cx.read_from_clipboard().unwrap().text()),
            Some(url)
        );

        view.read_with(cx, |view, _| {
            assert_eq!(view.runs.model.current().unwrap().id, other_run);
        });
        click(&mut visual, ["ports-source-0", "ports-source-1"][run]);
        view.read_with(cx, |view, _| {
            assert_eq!(view.runs.model.current().unwrap().id, id);
            assert!(view.tool_window_focused(ToolWindowId::Run));
        });
        click(&mut visual, PORTS);
        click(&mut visual, stop[run]);
        assert_eq!(fixture.state(id, cx), State::Stopping);
        assert!(view.read_with(cx, |view, _| view.runs.run_pids().all(|(run, _)| run != id)));
        cx.quit();
    }

    #[gpui::test]
    fn clicking_a_terminal_port_focuses_the_owning_tab(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let mut work = Workbench::new(dir.path(), cx);
        work.update(|view, window, cx| {
            view.terminal_environment = Environment {
                shell: std::env::current_exe().unwrap(),
                args: FIXTURE_ARGS.map(Into::into).into(),
                env: vec![(FIXTURE.into(), "1".into())],
            };
            view.new_shell_session(window, cx);
            view.terminal_environment = Environment {
                shell: "/bin/sh".into(),
                args: vec!["-c".into(), "exec /bin/sleep 60".into()],
                env: Vec::new(),
            };
            view.new_shell_session(window, cx);
        });
        work.until("terminal listener did not appear", |work| {
            work.visual
                .executor()
                .advance_clock(super::super::POLL_INTERVAL);
            work.read(|view, _| view.status_items.ports.rows.len() == 1)
        });
        assert_eq!(
            work.read(|view, cx| view.terminal.as_ref().unwrap().read(cx).active),
            1
        );
        work.click(PORTS);
        work.click("ports-source-0");
        work.read(|view, cx| {
            assert!(view.tool_window_focused(ToolWindowId::Terminal));
            assert_eq!(view.terminal.as_ref().unwrap().read(cx).active, 0);
        });
        cx.quit();
    }
}
