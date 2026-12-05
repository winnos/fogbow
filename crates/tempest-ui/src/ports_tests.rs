use std::{collections::BTreeMap, net::IpAddr};

use tempest_process::ports::{Listener, MAX_LISTENERS};

use crate::state::{
    ports::{Decision, Root, Row, Scheduler, Source, Trigger, merge, replace_rows},
    runs::RunId,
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

#[cfg(target_os = "macos")]
mod macos {
    use std::{
        io::{BufRead, BufReader},
        net::{Ipv4Addr, TcpListener},
    };

    use gpui::{TestAppContext, size};
    use tempest_process::{ChildPid, SpawnStdin, Spec, spawn_clean};

    use crate::{
        refactor_test_support::Workbench, state::tooltip::Content, status_items::PORTS,
        theme_adapter::length,
    };

    const FIXTURE: &str = "TEMPEST_UI_PORTS_FIXTURE";
    const COUNT: &str = "status-item-ports-count";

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
                    args: [
                        "--exact",
                        "ports::tests::macos::listener_fixture",
                        "--nocapture",
                    ]
                    .map(Into::into)
                    .into(),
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
        println!("\nListening on {}", listener.local_addr().unwrap().port());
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
}
