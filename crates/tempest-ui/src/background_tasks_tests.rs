use std::{fs, path::Path};

use gpui::{TestAppContext, size};
use tempest_lsp::{
    lifecycle::{Encoding, ServerId, State},
    progress::{Progress, Token},
};
use tempest_process::ExitStatus;
use tempest_watchers::{RuleFile, WatcherEvent};

use crate::{
    background_tasks::BACKGROUND_TASKS,
    file_watchers::{CONFIG_PATH, Update},
    refactor_test_support::Workbench,
    state::{
        background_tasks::Task,
        lsp::{Event, Status},
        runs::RunId,
        tooltip::Content,
    },
    theme_adapter::length,
};

const COUNT: &str = "status-item-background-tasks-count";
const WATCHER: &str = "Compile SCSS";
const FILE: &str = "styles/app.scss";
const SERVER: ServerId = ServerId(82);

fn progress() -> Progress {
    Progress {
        server: SERVER,
        token: Token::Number(1),
        title: "Initializing JS/TS features".into(),
        message: None,
        percentage: None,
        done: false,
    }
}

fn server_state(state: State) -> Event {
    Event::State {
        server: SERVER,
        state,
        connection: None,
    }
}

fn ready() -> Event {
    server_state(State::Ready {
        encoding: Encoding::Utf16,
        generation: 1,
    })
}

#[test]
fn titles_and_progress_follow_the_server_lifecycle() {
    assert_eq!(
        Task::Index(Path::new("/work/shop")).title(),
        "Indexing files — shop",
    );
    assert_eq!(
        Task::Starting("TypeScript").title(),
        "TypeScript server starting"
    );
    assert_eq!(
        Task::Watcher {
            rule: WATCHER,
            console: RunId(0),
            file: None
        }
        .title(),
        "Watcher: Compile SCSS",
    );

    let mut status = Status::default();
    let mut update = progress();
    status.update(&ready());
    status.update(&Event::Progress(update.clone()));
    assert_eq!(status.progress(), [update.clone()]);
    update.percentage = Some(40);
    status.update(&Event::Progress(update.clone()));
    assert_eq!(
        Task::Progress("Vue", &status.progress()[0]).title(),
        "Vue: Initializing JS/TS features 40%",
    );
    assert_eq!(status.progress(), [update.clone()]);
    update.done = true;
    status.update(&Event::Progress(update));
    assert!(status.progress().is_empty());
    status.update(&Event::Progress(progress()));
    assert_eq!(status.progress().len(), 1);
    status.update(&server_state(State::Starting));
    assert!(status.progress().is_empty());
}

fn widen(work: &mut Workbench) {
    work.visual
        .simulate_resize(size(length(1440.), length(900.)));
    work.settle();
}

fn assert_count(work: &mut Workbench, count: usize) {
    work.settle();
    assert!(work.bounds(BACKGROUND_TASKS).is_some());
    assert_eq!(work.bounds(COUNT).is_some(), count > 0);
    work.read(|view, _| {
        assert_eq!(
            view.tooltips.content_for(BACKGROUND_TASKS),
            Some(Content::Text(format!("Background Tasks — {count} running"))),
        );
    });
}

fn start_watcher(work: &mut Workbench, root: &Path) {
    let config = root.join(CONFIG_PATH);
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(
        config,
        include_str!("../../../fixtures/watchers-sample/.tempest/watchers.json"),
    )
    .unwrap();
    let rules = RuleFile::load(root).unwrap().rules().to_vec();
    work.update(|view, _, cx| {
        view.apply_watcher_update(root, Update::Rules(Ok(rules)), cx);
        view.apply_watcher_update(
            root,
            Update::Event(WatcherEvent::Started {
                rule: WATCHER.into(),
                file: Some(root.join(FILE)),
                paths: vec![FILE.into()],
            }),
            cx,
        );
    });
}

#[gpui::test]
fn the_count_tracks_server_startup_progress_and_watcher_events(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(dir.path(), cx);
    widen(&mut work);
    assert_count(&mut work, 0);

    work.update(|view, _, cx| {
        view.receive_language_event(view.lsp_epoch, server_state(State::Starting), cx);
    });
    assert_count(&mut work, 1);
    work.update(|view, _, cx| {
        view.receive_language_event(view.lsp_epoch, ready(), cx);
        view.receive_language_event(view.lsp_epoch, Event::Progress(progress()), cx);
    });
    assert_count(&mut work, 1);

    let root = work.root.clone();
    start_watcher(&mut work, &root);
    assert_count(&mut work, 2);
    work.update(|view, _, cx| {
        view.receive_language_event(
            view.lsp_epoch,
            Event::Progress(Progress {
                done: true,
                ..progress()
            }),
            cx,
        );
    });
    assert_count(&mut work, 1);
    work.update(|view, _, cx| {
        view.apply_watcher_update(
            &root,
            Update::Event(WatcherEvent::Finished {
                rule: WATCHER.into(),
                status: Some(ExitStatus::Code(0)),
                problems: Vec::new(),
            }),
            cx,
        );
    });
    assert_count(&mut work, 0);
}

#[gpui::test]
fn an_index_walk_on_another_root_is_counted_and_removed(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(dir.path(), cx);
    let root = work.root.join("indexed");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("note.txt"), "index me").unwrap();
    widen(&mut work);
    work.update(|view, _, cx| {
        view.ensure_quick_open_index(root, None, cx);
        assert_eq!(
            view.background_tasks(cx)
                .map(|task| task.title())
                .collect::<Vec<_>>(),
            ["Indexing files — indexed"],
        );
    });
    work.visual.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
    assert!(work.bounds(COUNT).is_some());
    assert_count(&mut work, 0);
}
