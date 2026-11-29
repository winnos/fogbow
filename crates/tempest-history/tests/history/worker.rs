use crate::support::Sandbox;
use std::{
    path::Path,
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};
use tempest_history::{Capture, EventKind, Expected, ProjectHistory, Retention, Worker};

const LIMIT: Duration = Duration::from_secs(5);

fn history(sandbox: &Sandbox) -> ProjectHistory {
    ProjectHistory::open(&sandbox.app_support, &sandbox.project, Retention::default()).unwrap()
}

fn save(history: &ProjectHistory, path: &str, bytes: &[u8]) {
    history
        .record(
            EventKind::Save,
            None,
            &[Capture::Content {
                path: Path::new(path),
                bytes,
            }],
        )
        .unwrap()
        .unwrap();
}

#[test]
fn jobs_run_in_order_on_the_named_history_thread() {
    let sandbox = Sandbox::new();
    let worker = Worker::spawn(Arc::new(history(&sandbox)));
    let (tx, rx) = mpsc::channel();
    for i in 0..4 {
        let tx = tx.clone();
        worker.run(move |_, _| {
            assert_eq!(thread::current().name(), Some("tempest-history"));
            tx.send(i).unwrap();
        });
    }
    drop(tx);

    assert!(worker.drain(LIMIT));
    assert_eq!(rx.into_iter().collect::<Vec<_>>(), [0, 1, 2, 3]);
}

#[test]
fn drain_returns_true_after_all_jobs_finish() {
    let sandbox = Sandbox::new();
    let worker = Worker::spawn(Arc::new(history(&sandbox)));
    worker.run(|history, _| save(history, "queued.ts", b"queued"));

    assert!(worker.drain(LIMIT));
    assert_eq!(history(&sandbox).events().unwrap().len(), 1);
}

#[test]
fn drain_times_out_when_a_job_cannot_finish() {
    let sandbox = Sandbox::new();
    let worker = Worker::spawn(Arc::new(history(&sandbox)));
    let (started, running) = mpsc::channel();
    let (release, blocked) = mpsc::channel();
    let (finished, done) = mpsc::channel();
    worker.run(move |_, _| {
        started.send(()).unwrap();
        blocked.recv().unwrap();
        finished.send(()).unwrap();
    });
    running.recv_timeout(LIMIT).unwrap();

    assert!(!worker.drain(Duration::ZERO));
    release.send(()).unwrap();
    done.recv_timeout(LIMIT).unwrap();
}

#[test]
fn dropping_the_worker_returns_while_its_queued_jobs_still_finish() {
    let sandbox = Sandbox::new();
    let worker = Worker::spawn(Arc::new(history(&sandbox)));
    let (release, blocked) = mpsc::channel();
    let (finished, done) = mpsc::channel();
    worker.run(move |_, _| blocked.recv().unwrap());
    worker.run(move |history, _| {
        save(history, "queued.ts", b"queued");
        finished.send(()).unwrap();
    });
    let (dropped, observe_drop) = mpsc::channel();
    let drop_thread = thread::spawn(move || {
        drop(worker);
        dropped.send(()).unwrap();
    });

    let returned_before_release = observe_drop.recv_timeout(LIMIT);
    release.send(()).unwrap();
    drop_thread.join().unwrap();
    returned_before_release.unwrap();
    done.recv_timeout(LIMIT).unwrap();
    assert_eq!(history(&sandbox).events().unwrap().len(), 1);
}

#[test]
fn saves_take_priority_over_queued_external_jobs_and_keep_fifo_order() {
    let sandbox = Sandbox::new();
    let worker = Worker::spawn(Arc::new(history(&sandbox)));
    let (started, running) = mpsc::channel();
    let (release, blocked) = mpsc::channel();
    worker.run_external(move |_, _| {
        started.send(()).unwrap();
        blocked.recv().unwrap();
    });
    running.recv_timeout(LIMIT).unwrap();
    let (tx, rx) = mpsc::channel();
    for (external, name) in [
        (true, "external 1"),
        (false, "save 1"),
        (true, "external 2"),
        (false, "save 2"),
    ] {
        let tx = tx.clone();
        let job = move |_: &ProjectHistory, _: &mut Expected| tx.send(name).unwrap();
        if external {
            worker.run_external(job);
        } else {
            worker.run(job);
        }
    }
    drop(tx);
    release.send(()).unwrap();

    assert!(worker.drain(LIMIT));
    assert_eq!(
        rx.into_iter().collect::<Vec<_>>(),
        ["save 1", "save 2", "external 1", "external 2"]
    );
}
