use gpui::{
    App, AsyncWindowContext, Global, Window,
    profiler::{self, FrameEvent, FrameTimingCollector},
};
use std::{
    process::Command,
    sync::mpsc,
    time::{Duration, Instant},
};

struct SceneSession {
    _trust_store: tempfile::TempDir,
}
impl Global for SceneSession {}

pub fn start(
    window: &mut Window,
    view: gpui::Entity<tempest_ui::foundation::Foundation>,
    tooltip_required: bool,
    tree_required: bool,
    cx: &mut App,
) {
    let trust_store = tempfile::Builder::new()
        .prefix("tempest-scene-")
        .tempdir()
        .expect("temporary scene trust store");
    std::fs::write(trust_store.path().join("trust.json"), "[]\n").expect("empty scene trust store");
    cx.set_global(SceneSession {
        _trust_store: trust_store,
    });
    profiler::set_trace_enabled(true);
    let collector = FrameTimingCollector::new();
    let window_id = window.window_handle().window_id();
    let scale = window.scale_factor();
    let executor = cx.background_executor().clone();
    window.spawn(cx, async move |cx: &mut AsyncWindowContext| {
        let started = Instant::now();
        let mut collector = collector;
        let mut submitted = None;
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
            // The callback on_next_frame runs before drawing. Read the submission
            // journal instead, then wait for the scene's initial redraws to settle.
            let arranged = cx.update(|_, cx| view.read(cx).documents_ready() && view.read(cx).active_syntax_ready() && (!tooltip_required || view.read(cx).tooltip_visible()) && (!tree_required || view.read(cx).tree_scene_ready(cx))).unwrap_or(false);
            if let (Some(last), Some(id)) = (submitted, window_number)
                && arranged && last.elapsed() >= Duration::from_millis(100) {
                eprintln!("tempest-scene-ready pid={} window={id} scale={scale}", std::process::id());
                break;
            }
            if started.elapsed() >= Duration::from_secs(30) {
                eprintln!("tempest-scene-failed: 30s timeout; waiting for submitted frame / idle redraws / window id: submitted={} window={window_number:?}", submitted.is_some());
                std::process::exit(1);
            }
            if cx.update(|_,_| ()).is_err() { break; }
        }
    }).detach();
}
