//! Scripted scenarios use the same tree expansion and scroll entry points as input.
use gpui::{App, Entity, MouseButton, MouseDownEvent, PlatformInput, Window};
use std::time::{Duration, Instant};
use tempest_ui::{
    foundation::Foundation,
    measurement::{self, RefactorSampleKind},
};

// Give the window monitor time to observe activation before the scene quits.
const MONITOR_QUIT_HOLD: Duration = Duration::from_millis(250);

fn trust_folder_for_scene(scene: &str) -> bool {
    matches!(scene, "perf-completion" | "perf-git-log" | "perf-postfix")
}

fn code_vision_off_for(scene: &str) -> bool {
    matches!(scene, "perf-fold" | "perf-editor-view" | "perf-postfix")
}

pub fn start(scene: &'static str, window: &mut Window, view: Entity<Foundation>, cx: &mut App) {
    view.update(cx, |view, _| view.freeze_server_memory_for_driver());
    if scene != "perf-power-save" {
        view.update(cx, |view, _| {
            view.disable_inlay_hints_for_driver();
            view.hide_highlighting_widget_for_driver();
        });
    }
    if code_vision_off_for(scene) {
        view.update(cx, |view, _| view.disable_code_vision_for_driver());
    }
    view.update(cx, |view, cx| {
        view.set_editor_aids_enabled(scene == "perf-editor-view", cx);
        if scene == "perf-frameworks" {
            view.prepare_frameworks_perf();
        }
        if scene == "perf-python-typing" {
            view.prepare_python_typing_driver();
        }
        if scene == "perf-large-untracked" {
            view.open_perf_large_untracked(cx);
        }
    });
    window
        .spawn(cx, async move |cx| {
            let readiness = (scene == "perf-lsp").then(|| LanguagePhase::Readiness.start());
            let mut deadline = Instant::now() + Duration::from_secs(30);
            let diagnostics = Diagnostics::from_settings(|name| std::env::var(name).ok());
            let startup = readiness.map_or_else(|| deadline.into(), WaitBudget::Language);
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(2))
                    .await;
                let interactive = cx
                    .update(|window, cx| {
                        view.update(cx, |view, cx| {
                            if view.trust_dialog_visible() {
                                view.answer_folder_trust(trust_folder_for_scene(scene), cx);
                            }
                        });
                        let frame =
                            measurement::record(|m| m.root_frame.is_some()).unwrap_or(false);
                        // Submission can precede native activation. Wait before the first
                        // scripted input; later foreground loss remains a hard failure.
                        if frame && view.read(cx).root_loaded(cx) && window.is_window_active() {
                            require_foreground(window);
                            window.dispatch_event(
                                PlatformInput::MouseDown(MouseDownEvent {
                                    button: MouseButton::Middle,
                                    ..Default::default()
                                }),
                                cx,
                            );
                        }
                        measurement::record(|m| m.interactive.is_some()).unwrap_or(false)
                    })
                    .unwrap_or(false);
                if interactive {
                    break;
                }
                startup.check("root rows / submitted root frame / handled input");
            }
            measurement::memory("interactive");
            if scene == "perf-large-untracked" {
                run_large_untracked(&view, cx, deadline).await;
                return;
            }
            if scene == "perf-git-log" {
                run_git_log(&view, cx, deadline).await;
                return;
            }
            if let Some(run) = in_memory_workload(scene) {
                run(&view, cx).await;
                return;
            }
            if scene == "perf-file"
                || scene == "perf-busy"
                || scene == "perf-palette"
                || scene == "perf-carets"
                || scene == "perf-find"
                || scene == "perf-lsp"
                || scene == "perf-completion"
                || scene == "perf-fold"
                || scene == "perf-git"
                || scene == "perf-find-tree"
                || scene == "perf-replace-preview"
                || scene == "perf-usages"
                || scene == "perf-search-everywhere"
                || scene == "perf-refactor"
            {
                let path = if matches!(
                    scene,
                    "perf-busy"
                        | "perf-palette"
                        | "perf-carets"
                        | "perf-find"
                        | "perf-lsp"
                        | "perf-completion"
                        | "perf-fold"
                        | "perf-git"
                        | "perf-find-tree"
                        | "perf-replace-preview"
                        | "perf-usages"
                        | "perf-search-everywhere"
                        | "perf-refactor"
                ) {
                    "src/compiler/checker.ts".into()
                } else {
                    std::env::var("TEMPEST_PERF_FILE").expect("perf-file relative path")
                };
                // The action picker needs an editor anchor. Markdown never starts a server.
                let path = if scene == "perf-refactor" {
                    "README.md".into()
                } else {
                    path
                };
                cx.update(|_, cx| {
                    view.update(cx, |view, cx| {
                        view.open_document(
                            std::path::PathBuf::from(
                                std::env::args_os().nth(1).expect("perf fixture root"),
                            )
                            .join(&path),
                            cx,
                        )
                    })
                })
                .ok();
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(2))
                        .await;
                    let ready = measurement::record(|m| m.files.iter().any(|f| f.text.is_some()))
                        .unwrap_or(false);
                    let coloured = scene == "perf-busy"
                        || path == "perf/huge.js"
                        || measurement::record(|m| m.files.iter().any(|f| f.coloured.is_some()))
                            .unwrap_or(false)
                        || scene == "perf-refactor";
                    if ready && coloured {
                        break;
                    }
                    cx.update(|window, cx| {
                        require_foreground(window);
                        window.dispatch_event(
                            PlatformInput::MouseDown(MouseDownEvent {
                                button: MouseButton::Middle,
                                ..Default::default()
                            }),
                            cx,
                        )
                    })
                    .ok();
                    startup.check("first submitted file text");
                }
                if let Some(readiness) = readiness {
                    run_language(view.clone(), cx, readiness).await;
                    return;
                }
                if scene == "perf-fold" {
                    run_fold(&view, cx).await;
                    return;
                }
                if scene == "perf-git" {
                    run_git(&view, cx).await;
                    return;
                }
                if scene == "perf-find-tree" {
                    run_find_tree(&view, cx).await;
                    return;
                }
                if scene == "perf-replace-preview" {
                    run_replace_preview(&view, cx).await;
                    return;
                }
                if scene == "perf-usages" {
                    run_usages(&view, cx).await;
                    return;
                }
                if scene == "perf-search-everywhere" {
                    run_search_everywhere(&view, cx).await;
                    return;
                }
                if scene == "perf-refactor" {
                    run_refactor(&view, cx).await;
                    return;
                }
                if scene == "perf-completion" {
                    if std::env::var("TEMPEST_PERF_COMPLETION_PHASE").as_deref() == Ok("snippet") {
                        run_snippet(view.clone(), cx).await;
                    } else {
                        run_completion(view.clone(), cx, deadline).await;
                    }
                    return;
                }
                if scene == "perf-find" {
                    run_find(view.clone(), cx, deadline).await;
                    return;
                }
                if scene == "perf-carets" {
                    run_carets(view.clone(), cx, deadline).await;
                    return;
                }
                if scene == "perf-palette" {
                    for (binding, phase) in [
                        (
                            "cmd-shift-p",
                            tempest_ui::state::measurement::PickerPhase::Palette,
                        ),
                        (
                            "cmd-p",
                            tempest_ui::state::measurement::PickerPhase::QuickOpen,
                        ),
                    ] {
                        cx.update(|window, cx| {
                            require_foreground(window);
                            measurement::record(|m| m.picker_phase = Some(phase));
                            window.dispatch_keystroke(gpui::Keystroke::parse(binding).unwrap(), cx);
                        })
                        .ok();
                        loop {
                            cx.background_executor()
                                .timer(Duration::from_millis(2))
                                .await;
                            if cx
                                .update(|_, cx| view.read(cx).picker_ready())
                                .unwrap_or(false)
                            {
                                break;
                            }
                            if Instant::now() >= deadline {
                                fail("picker and file index");
                            }
                        }
                        cx.update(|window, _| picker_frame(window, 0)).ok();
                        loop {
                            cx.background_executor()
                                .timer(Duration::from_millis(2))
                                .await;
                            let count = measurement::record(|m| match phase {
                                tempest_ui::state::measurement::PickerPhase::Palette => {
                                    m.palette_keystroke_samples.len()
                                }
                                tempest_ui::state::measurement::PickerPhase::QuickOpen => {
                                    m.quick_open_keystroke_samples.len()
                                }
                            })
                            .unwrap_or(0);
                            if count >= 100 {
                                break;
                            }
                            if Instant::now() >= deadline {
                                fail("100 submitted picker keys per phase");
                            }
                        }
                    }
                    while measurement::record(|m| m.has_pending_results()).unwrap_or(false) {
                        cx.background_executor()
                            .timer(Duration::from_millis(2))
                            .await;
                        if Instant::now() >= deadline {
                            fail("last rapid quick-open result");
                        }
                    }
                    // Preserve the rapid, one-frame-apart keystroke phases above.
                    // Sample results separately, awaiting each applied query so
                    // cancellation cannot bias p95 toward only the fastest jobs.
                    measurement::record(|m| {
                        m.picker_results_only = true;
                        m.quick_open_results_samples.clear();
                    });
                    for key in 0..100 {
                        cx.update(|window, _| picker_result_frame(window, key)).ok();
                        loop {
                            cx.background_executor()
                                .timer(Duration::from_millis(2))
                                .await;
                            if measurement::record(|m| m.quick_open_results_samples.len())
                                .unwrap_or(0)
                                > key
                            {
                                break;
                            }
                            if Instant::now() >= deadline {
                                fail("100 applied quick-open results");
                            }
                        }
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(100))
                        .await;
                    cx.update(|_, cx| cx.quit()).ok();
                    return;
                }
                let horizontal = path == "perf/min.js";
                if horizontal {
                    cx.update(|_, cx| view.update(cx, |view, cx| view.reveal_longest_line(cx)))
                        .ok();
                }
                if diagnostics
                    .as_ref()
                    .is_some_and(|diagnostics| diagnostics.wants("before-scroll"))
                {
                    measure_pause_point("before-scroll", diagnostics.as_ref(), &mut deadline, cx)
                        .await;
                }
                cx.update(|window, _| {
                    begin_scroll(
                        window,
                        view.clone(),
                        Some(horizontal),
                        scene == "perf-busy",
                        SCROLL_DURATION,
                    )
                })
                .ok();
                cx.background_executor()
                    .timer(Duration::from_millis(10_100))
                    .await;
                measurement::memory("file-scrolled");
                if scene == "perf-busy" {
                    let pid = cx
                        .update(|_, cx| view.read(cx).language_server_process_id())
                        .ok()
                        .flatten();
                    if let Some(pid) = pid {
                        let rss = cx
                            .background_executor()
                            .spawn(async move {
                                let output = std::process::Command::new("/bin/ps")
                                    .args(["-axo", "pid=,ppid=,rss="])
                                    .output()
                                    .expect("server memory process list");
                                let text = String::from_utf8_lossy(&output.stdout);
                                let rows: Vec<Vec<u32>> = text
                                    .lines()
                                    .map(|line| {
                                        line.split_whitespace()
                                            .filter_map(|s| s.parse().ok())
                                            .collect()
                                    })
                                    .collect();
                                let mut family = std::collections::HashSet::from([pid]);
                                loop {
                                    let before = family.len();
                                    for row in &rows {
                                        if row.len() == 3 && family.contains(&row[1]) {
                                            family.insert(row[0]);
                                        }
                                    }
                                    if family.len() == before {
                                        break;
                                    }
                                }
                                rows.iter()
                                    .filter(|r| {
                                        r.len() == 3 && r[0] != pid && family.contains(&r[0])
                                    })
                                    .map(|r| r[2] as f64 * 1024. / 1_000_000.)
                                    .sum::<f64>()
                            })
                            .await;
                        measurement::record(|m| m.server_resident_mb = Some(rss));
                    }
                    let progress = cx
                        .update(|_, cx| view.read(cx).language_server_progress_seen())
                        .unwrap_or(false);
                    if !progress {
                        fail("server work-done progress (see LSP trace)");
                    }
                }
            }
            if scene == "perf-memory" {
                let kind = std::env::var("TEMPEST_PERF_MEMORY_KIND");
                let large = kind.as_deref() == Ok("large");
                let tree_control = diagnostics.is_some() && kind.as_deref() == Ok("tree-control");
                if large || tree_control {
                    for path in ["tests", "tests/baselines", "tests/baselines/reference"] {
                        loop {
                            let ready = cx
                                .update(|_, cx| {
                                    view.update(cx, |view, cx| view.expand_tree_path(path, cx))
                                })
                                .unwrap_or(false);
                            if ready {
                                break;
                            }
                            cx.background_executor()
                                .timer(Duration::from_millis(5))
                                .await;
                            if Instant::now() >= deadline {
                                fail(path);
                            }
                        }
                    }
                }
                let paths: &[&str] = if tree_control {
                    &[]
                } else if large {
                    &[
                        "src/compiler/checker.ts",
                        "src/compiler/types.ts",
                        "src/compiler/parser.ts",
                        "src/compiler/scanner.ts",
                        "src/compiler/utilities.ts",
                        "src/compiler/transformer.ts",
                        "src/compiler/visitorPublic.ts",
                        "src/compiler/binder.ts",
                        "src/compiler/commandLineParser.ts",
                        "src/compiler/emitter.ts",
                    ]
                } else {
                    &["perf/typescript.js", "perf/min.js", "perf/huge.js"]
                };
                cx.update(|_, cx| {
                    view.update(cx, |view, cx| {
                        let root = std::path::PathBuf::from(
                            std::env::args_os().nth(1).expect("perf fixture root"),
                        );
                        for path in paths {
                            view.open_document(root.join(path), cx);
                        }
                    });
                })
                .ok();
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(5))
                        .await;
                    if cx
                        .update(|_, cx| {
                            view.read(cx).documents_ready()
                                && view.read(cx).open_document_ids().len() == paths.len()
                        })
                        .unwrap_or(false)
                    {
                        break;
                    }
                    if Instant::now() >= deadline {
                        fail("all memory-scenario documents loaded");
                    }
                }
                // Draw the adopted buffers and let retired frame closures release snapshots.
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                if large {
                    measure_pause_point("source-tabs", diagnostics.as_ref(), &mut deadline, cx)
                        .await;
                } else if tree_control {
                    measure_pause_point(
                        "closed-tabs-control",
                        diagnostics.as_ref(),
                        &mut deadline,
                        cx,
                    )
                    .await;
                } else {
                    measurement::memory("performance-tabs");
                }
                if large {
                    while !cx
                        .update(|_, cx| view.read(cx).language_server_documents_synced())
                        .unwrap_or(false)
                    {
                        if Instant::now() >= deadline {
                            fail("LSP document sync before closing memory-scenario tabs");
                        }
                        cx.background_executor()
                            .timer(Duration::from_millis(5))
                            .await;
                    }
                    cx.update(|_, cx| {
                        view.update(cx, |view, cx| {
                            for id in view.open_document_ids() {
                                view.close_document(id, cx);
                            }
                        })
                    })
                    .ok();
                    cx.background_executor()
                        .timer(Duration::from_millis(200))
                        .await;
                    let closed = cx
                        .update(|_, cx| view.read(cx).open_document_ids().is_empty())
                        .unwrap_or(false);
                    if !closed {
                        fail("all source tabs closed");
                    }
                    measure_pause_point("closed-tabs", diagnostics.as_ref(), &mut deadline, cx)
                        .await;
                }
            }
            if scene == "perf-tree" {
                for path in ["tests", "tests/baselines", "tests/baselines/reference"] {
                    loop {
                        let loaded = cx
                            .update(|_, cx| {
                                view.update(cx, |view, cx| view.expand_tree_path(path, cx))
                            })
                            .unwrap_or(false);
                        if loaded {
                            break;
                        }
                        cx.update(|window, cx| {
                            require_foreground(window);
                            window.dispatch_event(
                                PlatformInput::MouseDown(MouseDownEvent {
                                    button: MouseButton::Middle,
                                    ..Default::default()
                                }),
                                cx,
                            );
                        })
                        .ok();
                        cx.background_executor()
                            .timer(Duration::from_millis(5))
                            .await;
                        if Instant::now() >= deadline {
                            fail(path);
                        }
                    }
                }
                // Let the final rows reach submission before the scroll interval starts.
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(2))
                        .await;
                    if measurement::record(|m| {
                        m.listings.last().is_some_and(|l| l.visible.is_some())
                    })
                    .unwrap_or(false)
                    {
                        break;
                    }
                    if Instant::now() >= deadline {
                        fail("huge directory rows submission");
                    }
                }
                if diagnostics
                    .as_ref()
                    .is_some_and(|diagnostics| diagnostics.wants("before-scroll"))
                {
                    measure_pause_point("before-scroll", diagnostics.as_ref(), &mut deadline, cx)
                        .await;
                }
                cx.update(|window, _| {
                    begin_scroll(window, view.clone(), None, false, SCROLL_DURATION)
                })
                .ok();
                cx.background_executor()
                    .timer(Duration::from_millis(10_100))
                    .await;
                measurement::memory("tree-scrolled");
            }
            cx.background_executor().timer(MONITOR_QUIT_HOLD).await;
            cx.update(|_, cx| cx.quit()).ok();
        })
        .detach();
}
struct Diagnostics {
    gate: std::path::PathBuf,
    points: String,
}

impl Diagnostics {
    fn from_settings(mut get: impl FnMut(&str) -> Option<String>) -> Option<Self> {
        if get("TEMPEST_MEASURE").as_deref() != Some("1")
            || get("TEMPEST_PERF_DIAGNOSTIC").as_deref() != Some("1")
        {
            return None;
        }
        let gate = get("TEMPEST_PERF_GATE").filter(|path| !path.is_empty())?;
        Some(Self {
            gate: gate.into(),
            points: get("TEMPEST_PERF_PAUSE").unwrap_or_default(),
        })
    }

    fn wants(&self, point: &str) -> bool {
        self.points.split(',').any(|requested| requested == point)
    }

    async fn hold(
        &self,
        point: &str,
        pause: DiagnosticPause,
        deadline: &mut Instant,
        cx: &mut gpui::AsyncWindowContext,
    ) {
        let mut sample = pause.started + Duration::from_millis(500);
        loop {
            let now = Instant::now();
            let open =
                std::fs::read_to_string(&self.gate).is_ok_and(|value| value.trim_end() == point);
            match pause.release(now, open, deadline) {
                Ok(true) => return,
                Ok(false) => {}
                Err(message) => fail(message),
            }
            if now >= sample {
                measurement::memory("diagnostic-rss-sample");
                eprintln!(
                    "{}",
                    pause_line(
                        "tempest-perf-pause-sample",
                        point,
                        last_rss("diagnostic-rss-sample")
                    )
                );
                sample = now + Duration::from_millis(500);
            }
            cx.background_executor()
                .timer(Duration::from_millis(20))
                .await;
        }
    }
}

struct DiagnosticPause {
    started: Instant,
}

impl DiagnosticPause {
    fn release(
        &self,
        now: Instant,
        gate_open: bool,
        deadline: &mut Instant,
    ) -> Result<bool, &'static str> {
        let elapsed = now - self.started;
        if elapsed >= Duration::from_secs(60) {
            return Err("diagnostic pause expired");
        }
        if gate_open {
            *deadline += elapsed;
        }
        Ok(gate_open)
    }
}

fn last_rss(name: &str) -> f64 {
    measurement::record(|m| {
        m.memory
            .last()
            .filter(|mark| mark.name == name)
            .map(|mark| mark.resident_mb)
    })
    .flatten()
    .expect("diagnostic Mach RSS mark")
}

fn pause_line(prefix: &str, point: &str, rss: f64) -> String {
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system time")
        .as_nanos();
    format!(
        "{prefix} point={point} pid={} rss_mb={rss:.6} at_ns={at}",
        std::process::id()
    )
}

fn mark_and_announce(
    point: &str,
    diagnostics: Option<&Diagnostics>,
    mark: impl FnOnce(&str),
    sample: impl FnOnce(&str) -> f64,
    announce: impl FnOnce(String),
) -> Option<DiagnosticPause> {
    mark(point);
    diagnostics.filter(|diagnostics| diagnostics.wants(point))?;
    let started = Instant::now();
    announce(pause_line("tempest-perf-pause", point, sample(point)));
    Some(DiagnosticPause { started })
}

async fn measure_pause_point(
    point: &str,
    diagnostics: Option<&Diagnostics>,
    deadline: &mut Instant,
    cx: &mut gpui::AsyncWindowContext,
) {
    if let Some(pause) =
        mark_and_announce(point, diagnostics, measurement::memory, last_rss, |line| {
            eprintln!("{line}")
        })
    {
        diagnostics
            .expect("configured diagnostic pause")
            .hold(point, pause, deadline, cx)
            .await;
    }
}

#[cfg(test)]
mod diagnostic_tests {
    use super::*;

    fn config() -> Diagnostics {
        Diagnostics {
            gate: "/tmp/gate".into(),
            points: "source-tabs".into(),
        }
    }

    #[test]
    fn diagnostic_pauses_are_off_unless_all_variables_are_set() {
        let variables = [
            ("TEMPEST_MEASURE", "1"),
            ("TEMPEST_PERF_DIAGNOSTIC", "1"),
            ("TEMPEST_PERF_GATE", "/tmp/gate"),
        ];
        for &(missing, _) in &variables {
            assert!(
                Diagnostics::from_settings(|name| variables
                    .iter()
                    .find(|&&(key, _)| name == key && key != missing)
                    .map(|&(_, value)| value.into()))
                .is_none()
            );
        }
        assert!(
            Diagnostics::from_settings(|name| variables
                .iter()
                .find(|&&(key, _)| key == name)
                .map(|&(_, value)| value.into()))
            .is_some()
        );
    }

    #[test]
    fn a_pause_comes_after_its_mark_and_announces_pid_and_rss() {
        let events = std::cell::RefCell::new(Vec::new());
        let pause = mark_and_announce(
            "source-tabs",
            Some(&config()),
            |name| events.borrow_mut().push(format!("mark {name}")),
            |_| 127.25,
            |line| events.borrow_mut().push(line),
        );
        assert!(pause.is_some());
        let events = events.into_inner();
        assert_eq!(events[0], "mark source-tabs");
        assert!(
            events[1].starts_with(&format!(
                "tempest-perf-pause point=source-tabs pid={} rss_mb=127.250000 at_ns=",
                std::process::id()
            )),
            "{}",
            events[1]
        );
    }

    #[test]
    fn a_pause_rebases_the_scenario_deadline() {
        let start = Instant::now();
        let mut deadline = start + Duration::from_secs(30);
        let pause = DiagnosticPause {
            started: start + Duration::from_secs(10),
        };
        let now = start + Duration::from_secs(45);
        assert_eq!(pause.release(now, true, &mut deadline), Ok(true));
        assert_eq!(deadline - now, Duration::from_secs(20));
    }

    #[test]
    fn an_expired_pause_fails_the_diagnostic_run() {
        let start = Instant::now();
        let pause = DiagnosticPause { started: start };
        let mut deadline = start + Duration::from_secs(30);
        assert_eq!(
            pause.release(start + Duration::from_secs(59), false, &mut deadline),
            Ok(false)
        );
        assert_eq!(
            pause.release(start + Duration::from_secs(60), true, &mut deadline),
            Err("diagnostic pause expired")
        );
        assert_eq!(deadline, start + Duration::from_secs(30));
    }
}

const SCROLL_DURATION: Duration = Duration::from_secs(10);

fn begin_scroll(
    window: &mut Window,
    view: Entity<Foundation>,
    editor: Option<bool>,
    request_definition: bool,
    duration: Duration,
) {
    let start = Instant::now();
    let at = measurement::at(start);
    measurement::record(|m| m.scroll_window = Some((at, at + duration.as_secs_f64() * 1_000.)));
    scroll_frame(
        window,
        view,
        start,
        editor,
        request_definition,
        duration,
        None,
    );
}
fn scroll_frame(
    window: &mut Window,
    view: Entity<Foundation>,
    start: Instant,
    editor: Option<bool>,
    request_definition: bool,
    duration: Duration,
    fold_origin: Option<f32>,
) {
    window.on_next_frame(move |window, cx| {
        require_foreground(window);
        let elapsed = start.elapsed();
        if elapsed >= duration {
            if request_definition {
                fail("ready connection for pending definition");
            }
            return;
        }
        let elapsed = elapsed.as_secs_f32();
        let requested = request_definition
            && view.update(cx, |view, cx| {
                if !view.language_server_ready() {
                    return false;
                }
                // The pinned checker fixture starts with this import prefix; request
                // on its first imported identifier, rather than on the keyword.
                view.select_at("import {\n    ".len(), false, false, cx);
                view.go_to_definition(cx)
            });
        if requested {
            eprintln!("tempest-perf-definition-requested");
        }
        let moved = view.update(cx, |view, cx| {
            if let Some(origin) = fold_origin {
                let probe = view
                    .perf_fold_probe()
                    .unwrap_or_else(|| fold_failed("missing scroll probe"));
                if probe.scroll >= probe.scroll_max {
                    return false;
                }
                view.scroll_editor_by_axis(origin + elapsed * 3_000., false, cx);
                return true;
            }
            if let Some(horizontal) = editor {
                view.scroll_editor_by_axis(elapsed * 3_000., horizontal, cx)
            } else {
                view.scroll_tree(elapsed * 3_000., cx)
            }
            true
        });
        if moved {
            scroll_frame(
                window,
                view,
                start,
                editor,
                request_definition && !requested,
                duration,
                fold_origin,
            );
        }
    });
}

fn fold_failed(reason: &str) -> ! {
    eprintln!("tempest-perf-failed: perf-fold {reason}");
    std::process::exit(1)
}

async fn wait_fold_viewport(
    view: &Entity<Foundation>,
    cx: &mut gpui::AsyncWindowContext,
    after: f64,
    waiting: &str,
    accepts: impl Fn(&measurement::FoldProbe) -> bool,
) -> measurement::FoldProbe {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(probe) = cx
            .update(|window, cx| {
                require_foreground(window);
                measurement::collect(cx);
                view.read(cx).perf_fold_probe().filter(|probe| {
                    accepts(probe)
                        && measurement::record(|m| {
                            m.fold_ready(probe.revision, probe.count, probe.fresh, after)
                        })
                        .unwrap_or(false)
                })
            })
            .expect("fold viewport window")
        {
            return probe;
        }
        if Instant::now() >= until {
            fail(waiting);
        }
        cx.background_executor()
            .timer(Duration::from_millis(2))
            .await;
    }
}

async fn run_fold(view: &Entity<Foundation>, cx: &mut gpui::AsyncWindowContext) {
    use tempest_ui::state::measurement::FOLD_KEY_SAMPLES;

    let (document, requested) = cx
        .update(|window, cx| {
            require_foreground(window);
            let document = view.update(cx, |view, cx| {
                view.focus_editor(window, cx);
                view.begin_perf_fold()
                    .unwrap_or_else(|| {
                        fold_failed("measurement or checker document is unavailable")
                    })
                    .revision
                    .document
            });
            let requested = measurement::now();
            window.dispatch_keystroke(gpui::Keystroke::parse("alt-cmd-{").unwrap(), cx);
            (document, requested)
        })
        .expect("Fold All window");
    let folded = wait_fold_viewport(
        view,
        cx,
        requested,
        "fresh and submitted Fold All map",
        |probe| probe.revision.document == document,
    )
    .await;

    // Fold All hides most of checker.ts inside this function. Keep its nested folds.
    let unfolded_at = cx
        .update(|window, cx| {
            require_foreground(window);
            view.update(cx, |view, cx| {
                let header = view
                    .perf_fold_location(1475, "export function createTypeChecker(", 0, cx)
                    .unwrap_or_else(|| fold_failed("missing visible createTypeChecker header"));
                view.select_at(header.start, false, false, cx);
            });
            let requested = measurement::now();
            window.dispatch_keystroke(gpui::Keystroke::parse("alt-cmd-]").unwrap(), cx);
            requested
        })
        .expect("Unfold window");
    let unfolded = wait_fold_viewport(
        view,
        cx,
        unfolded_at,
        "submitted nested folds after Unfold",
        |probe| {
            probe.revision.document == document
                && probe.revision.generation != folded.revision.generation
                && probe.count + 1 == folded.count
        },
    )
    .await;

    let (scroll, positioned) = cx
        .update(|_, cx| {
            view.update(cx, |view, cx| {
                let location = view
                    .perf_fold_location(
                        26630,
                        "    function inferFromLiteralPartsToTemplateLiteral(",
                        0,
                        cx,
                    )
                    .unwrap_or_else(|| fold_failed("missing folded scroll start"));
                let positioned = measurement::now();
                view.scroll_editor_by_axis(location.scroll, false, cx);
                (location.scroll, positioned)
            })
        })
        .expect("fold scroll window");
    wait_fold_viewport(
        view,
        cx,
        positioned,
        "submitted folded scroll start",
        |probe| probe.revision == unfolded.revision && probe.scroll == scroll,
    )
    .await;

    cx.update(|window, _| {
        let start = Instant::now();
        measurement::record(|m| m.fold_scroll(measurement::at(start))).expect("fold measurement");
        scroll_frame(
            window,
            view.clone(),
            start,
            Some(false),
            false,
            SCROLL_DURATION,
            Some(scroll),
        );
    })
    .expect("fold scroll window");
    cx.background_executor()
        .timer(Duration::from_millis(10_100))
        .await;
    cx.update(|_, cx| measurement::collect(cx))
        .expect("fold submission journal");
    if let Err(error) = measurement::record(|m| m.finish_fold_scroll()).expect("fold measurement") {
        fold_failed(error);
    }

    let (pin, positioned) = cx
        .update(|window, cx| {
            require_foreground(window);
            view.update(cx, |view, cx| {
                const PREFIX: &str = "    var pote";
                let location = view
                    .perf_fold_location(
                        2356,
                        "    var potentialUnusedRenamedBindingElementsInTypes:",
                        20,
                        cx,
                    )
                    .unwrap_or_else(|| {
                        fold_failed("typing pin is hidden, changed or within 20 rows of an anchor")
                    });
                let pin = location.start + PREFIX.len();
                let positioned = measurement::now();
                view.select_at(pin, false, false, cx);
                view.scroll_editor_by_axis(location.scroll, false, cx);
                (pin, positioned)
            })
        })
        .expect("fold typing window");
    wait_fold_viewport(
        view,
        cx,
        positioned,
        "submitted viewport at the safe typing pin",
        |probe| probe.revision == unfolded.revision && probe.head == pin,
    )
    .await;
    cx.update(|_, cx| view.read(cx).begin_perf_fold_typing())
        .expect("fold typing window")
        .expect("fold measurement");

    for key in 0..FOLD_KEY_SAMPLES {
        let owner = view.clone();
        cx.update(|window, _| {
            window.on_next_frame(move |window, cx| {
                require_foreground(window);
                let probe = |cx: &App| {
                    owner
                        .read(cx)
                        .perf_fold_probe()
                        .unwrap_or_else(|| fold_failed("missing typing probe"))
                };
                let before = probe(cx);
                let offset = key % 2;
                if before.revision.document != document
                    || before.head != pin + offset
                    || before.count != unfolded.count
                {
                    fold_failed("typing pin, document or fold count changed before input");
                }
                let stroke = if offset == 0 { "x" } else { "backspace" };
                let start = measurement::now();
                window.dispatch_keystroke(gpui::Keystroke::parse(stroke).unwrap(), cx);
                let after = probe(cx);
                if after.revision.document != document
                    || after.revision.version != before.revision.version + 1
                    || after.head != pin + 1 - offset
                    || after.count != unfolded.count
                {
                    fold_failed(
                        "platform key did not edit the pinned document and preserve its folds",
                    );
                }
                measurement::record(|m| m.fold_key(after.revision, start))
                    .expect("fold measurement");
            });
        })
        .expect("fold input frame");
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(2),
            |_| {
                measurement::record(|m| {
                    if let Some(error) = m.fold_error() {
                        fold_failed(error);
                    }
                    m.fold.as_ref().unwrap().keystroke_ms.len() > key
                })
                .expect("fold measurement")
            },
            "exact folded keystroke submission",
        )
        .await;
    }
    cx.update(|_, cx| {
        if let Err(error) = view.read(cx).finish_perf_fold() {
            fold_failed(error);
        }
        cx.quit();
    })
    .expect("fold shutdown window");
}
fn fail(waiting: &str) -> ! {
    eprintln!("tempest-perf-failed: timed out waiting for {waiting}");
    std::process::exit(1)
}

fn require_foreground(window: &Window) {
    if !window.is_window_active() {
        eprintln!("tempest-perf-failed: foreground lost before scripted input");
        std::process::exit(1);
    }
}

fn picker_frame(window: &mut Window, key: usize) {
    window.on_next_frame(move |window, cx| {
        require_foreground(window);
        let stroke = if key.is_multiple_of(2) {
            "a"
        } else {
            "backspace"
        };
        window.dispatch_keystroke(gpui::Keystroke::parse(stroke).unwrap(), cx);
        if key + 1 < 100 {
            picker_frame(window, key + 1);
        }
    });
}

fn completion_stroke(key: usize) -> &'static str {
    if key.is_multiple_of(2) {
        "d"
    } else {
        "backspace"
    }
}
fn completion_frame(window: &mut Window, view: Entity<Foundation>, phase: usize, key: usize) {
    window.on_next_frame(move |window, cx| {
        require_foreground(window);
        let state = view
            .read(cx)
            .completion_state()
            .expect("completion list before stroke");
        measurement::record(|m| {
            m.completion_phase = Some(phase);
            m.completion_expected = Some((state.list, state.revision + 1));
        });
        window.dispatch_keystroke(gpui::Keystroke::parse(completion_stroke(key)).unwrap(), cx);
        if phase == 0 && key + 1 < 100 {
            completion_frame(window, view, phase, key + 1);
        }
    });
}

enum CompletionWait {
    ServerReadiness,
    List,
}
impl CompletionWait {
    fn description(self) -> &'static str {
        match self {
            Self::ServerReadiness => {
                "NOT RUN: completion server did not settle within the scenario limit"
            }
            Self::List => "completion server did not return a list within the scenario limit",
        }
    }
}

async fn run_completion(
    view: Entity<Foundation>,
    cx: &mut gpui::AsyncWindowContext,
    deadline: Instant,
) {
    language_wait(
        &view,
        cx,
        deadline,
        |v| v.language_server_settled() && v.language_server_progress_seen(),
        CompletionWait::ServerReadiness.description(),
    )
    .await;
    let text = std::fs::read_to_string(
        std::path::PathBuf::from(std::env::args_os().nth(1).unwrap())
            .join("src/compiler/checker.ts"),
    )
    .expect("pinned completion fixture")
    .replace("\r\n", "\n");
    assert_eq!(text.lines().nth(1480), Some(""), "fixed completion line");
    let caret = text.split_inclusive('\n').take(1480).map(str::len).sum();
    cx.update(|window, cx| {
        require_foreground(window);
        view.update(cx, |view, cx| {
            view.focus_editor(window, cx);
            view.select_at(caret, false, false, cx);
        });
        window.dispatch_keystroke(gpui::Keystroke::parse("a").unwrap(), cx);
    })
    .expect("completion seed");
    loop {
        cx.background_executor()
            .timer(Duration::from_millis(2))
            .await;
        if cx
            .update(|window, cx| {
                window.is_action_available(&tempest_ui::actions::TriggerCompletion, cx)
            })
            .unwrap_or(false)
        {
            break;
        }
        if Instant::now() >= deadline {
            fail("completion action available after seed");
        }
    }
    cx.update(|window, cx| {
        require_foreground(window);
        window.dispatch_action(Box::new(tempest_ui::actions::TriggerCompletion), cx);
    })
    .expect("completion action");
    language_wait(
        &view,
        cx,
        deadline,
        |view| view.completion_state().is_some_and(|state| state.visible),
        CompletionWait::List.description(),
    )
    .await;
    let count = cx
        .update(|_, cx| view.read(cx).completion_state().unwrap().item_count)
        .unwrap();
    eprintln!("tempest-perf-completion-items: {count}");
    if count < 1000 {
        fail("completion list has fewer than 1000 underlying items");
    }
    let phase_deadline = Instant::now() + Duration::from_secs(120);
    cx.update(|window, _| completion_frame(window, view.clone(), 0, 0))
        .unwrap();
    language_wait(
        &view,
        cx,
        phase_deadline,
        |_| measurement::record(|m| m.completion_phases[0].samples.len() >= 100).unwrap_or(false),
        "completion document submissions",
    )
    .await;
    if !measurement::record(|m| m.finish_completion_phase(0)).unwrap_or(false) {
        fail("completion item count, samples or popup visibility");
    }
    measurement::record(|m| m.completion_phase = None);
    // Settle the final rank before taking the next revision's baseline.
    language_wait(
        &view,
        cx,
        phase_deadline,
        |view| {
            view.completion_state().is_some_and(|s| {
                measurement::record(|m| m.completion_ranked.get(&s.list) == Some(&s.revision))
                    .unwrap_or(false)
            })
        },
        "last completion rank",
    )
    .await;
    for key in 0..100 {
        cx.update(|window, _| completion_frame(window, view.clone(), 1, key))
            .unwrap();
        language_wait(
            &view,
            cx,
            Instant::now() + Duration::from_secs(1),
            |_| {
                measurement::record(|m| m.completion_phases[1].samples.len() == key + 1)
                    .unwrap_or(false)
            },
            "completion ranked revision submission within 1 second",
        )
        .await;
    }
    if !measurement::record(|m| m.finish_completion_phase(1)).unwrap_or(false) {
        fail("complete revision-tagged completion filter phase");
    }
    measurement::record(|m| m.completion_phase = None);
    run_informational_completion(&mut NativeInformationalCompletion {
        view: &view,
        cx,
        deadline: phase_deadline,
    })
    .await;
}

trait InformationalCompletion {
    fn retrigger(&mut self) -> Result<Option<u64>, String>;
    async fn wait_for_row(
        &mut self,
        ready: impl Fn(Option<measurement::CompletionState>) -> bool,
    ) -> Result<(), String>;
    fn accept(&mut self) -> Result<(), String>;
    async fn wait_for_submission(&mut self) -> Result<(), String>;
    fn finish(&mut self, failure: Option<String>);
}

async fn run_informational_completion(driver: &mut impl InformationalCompletion) {
    let result = async {
        let previous = driver.retrigger()?;
        driver
            .wait_for_row(|state| {
                state.is_some_and(|state| {
                    Some(state.list) != previous && state.visible && state.resolved
                })
            })
            .await?;
        driver.accept()?;
        driver.wait_for_submission().await
    }
    .await;
    driver.finish(result.err());
}

struct NativeInformationalCompletion<'a> {
    view: &'a Entity<Foundation>,
    cx: &'a mut gpui::AsyncWindowContext,
    deadline: Instant,
}

impl InformationalCompletion for NativeInformationalCompletion<'_> {
    fn retrigger(&mut self) -> Result<Option<u64>, String> {
        // The gated strokes can leave the selected row's resolve in a terminal state.
        self.cx
            .update(|window, cx| {
                require_foreground(window);
                let gated_list = self
                    .view
                    .read(cx)
                    .completion_state()
                    .map(|state| state.list);
                window.dispatch_action(Box::new(tempest_ui::actions::TriggerCompletion), cx);
                gated_list
            })
            .map_err(|error| format!("re-trigger completion: {error}"))
    }

    async fn wait_for_row(
        &mut self,
        ready: impl Fn(Option<measurement::CompletionState>) -> bool,
    ) -> Result<(), String> {
        wait_for_language(
            self.view,
            self.cx,
            self.deadline.into(),
            |view| ready(view.completion_state()),
            "resolved completion row for informational accept",
        )
        .await
        .map_err(|waiting| format!("timed out waiting for {waiting}"))
    }

    fn accept(&mut self) -> Result<(), String> {
        self.cx
            .update(|window, cx| {
                require_foreground(window);
                window.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), cx);
            })
            .map_err(|error| format!("accept resolved completion: {error}"))
    }

    async fn wait_for_submission(&mut self) -> Result<(), String> {
        wait_for_language(
            self.view,
            self.cx,
            self.deadline.into(),
            |_| measurement::record(|m| !m.completion_accept_ms.is_empty()).unwrap_or(false),
            "resolved completion accept submission",
        )
        .await
        .map_err(|waiting| format!("timed out waiting for {waiting}"))
    }

    fn finish(&mut self, failure: Option<String>) {
        if let Some(reason) = failure {
            measurement::record(|m| m.completion_informational_failure = Some(reason));
        }
        gpui::AsyncApp::update(self.cx, |cx| cx.quit());
    }
}

const SNIPPET_LABEL: &str = "setCachedType";
const SNIPPET_PREFIX: &str = "setCachedTyp";

async fn run_snippet(view: Entity<Foundation>, cx: &mut gpui::AsyncWindowContext) {
    use tempest_ui::state::measurement::{SNIPPET_CARETS, SnippetSampleKind};

    let deadline = Instant::now() + Duration::from_secs(60);
    language_wait(
        &view,
        cx,
        deadline,
        |view| view.language_server_settled() && view.language_server_progress_seen(),
        "snippet server readiness",
    )
    .await;
    let fixture = std::path::PathBuf::from(std::env::args_os().nth(1).unwrap());
    let text = std::fs::read_to_string(fixture.join("src/compiler/checker.ts"))
        .expect("pinned snippet fixture")
        .replace("\r\n", "\n");
    assert_eq!(text.lines().nth(1480), Some(""), "fixed snippet line");
    let caret = text.split_inclusive('\n').take(1480).map(str::len).sum();
    cx.update(|window, cx| {
        require_foreground(window);
        view.update(cx, |view, cx| {
            view.arrange_perf_snippet_seed(caret, SNIPPET_PREFIX, window, cx);
            assert_eq!(view.editor_selection_count(), SNIPPET_CARETS);
        });
    })
    .expect("snippet carets and editor seed");
    loop {
        cx.background_executor()
            .timer(Duration::from_millis(2))
            .await;
        if cx
            .update(|window, cx| {
                require_foreground(window);
                window.is_action_available(&tempest_ui::actions::TriggerCompletion, cx)
            })
            .unwrap_or(false)
        {
            break;
        }
        if Instant::now() >= deadline {
            fail("snippet completion action available");
        }
    }
    cx.update(|window, cx| {
        require_foreground(window);
        window.dispatch_action(Box::new(tempest_ui::actions::TriggerCompletion), cx);
    })
    .expect("snippet completion request");
    language_wait(
        &view,
        cx,
        deadline,
        |view| {
            view.completion_state().is_some_and(|state| state.visible)
                && view
                    .selected_completion_snippet_stops(SNIPPET_LABEL)
                    .is_some()
        },
        "resolved snippet seed selection",
    )
    .await;
    let stop_count = cx
        .update(|_, cx| {
            view.read(cx)
                .selected_completion_snippet_stops(SNIPPET_LABEL)
                .unwrap()
        })
        .expect("resolved snippet stop count");
    eprintln!(
        "tempest-perf-snippet-seed label={SNIPPET_LABEL} prefix={SNIPPET_PREFIX} stops={stop_count}"
    );
    if stop_count < 3 {
        fail("snippet seed with two placeholders and a final stop");
    }
    measurement::record(|m| m.begin_snippet(SNIPPET_LABEL, stop_count));
    snippet_frame(&view, cx, "enter", SnippetSampleKind::Accept);
    language_wait(
        &view,
        cx,
        deadline,
        |_| {
            measurement::record(|m| {
                m.snippet
                    .as_ref()
                    .is_some_and(|record| record.accept_ms.is_some())
            })
            .unwrap_or(false)
        },
        "submitted snippet accept",
    )
    .await;
    for key in 0..100 {
        let stroke = if key % 2 == 0 { "a" } else { "backspace" };
        snippet_frame(&view, cx, stroke, SnippetSampleKind::Keystroke);
        language_wait(
            &view,
            cx,
            deadline,
            |_| {
                measurement::record(|m| {
                    m.snippet
                        .as_ref()
                        .is_some_and(|record| record.keystroke_ms.len() == key + 1)
                })
                .unwrap_or(false)
            },
            "submitted snippet key with matching selections",
        )
        .await;
    }
    snippet_frame(&view, cx, "tab", SnippetSampleKind::Tab);
    language_wait(
        &view,
        cx,
        deadline,
        |_| {
            measurement::record(|m| {
                m.snippet
                    .as_ref()
                    .is_some_and(|record| record.stop == 1 && record.tab_ms.is_some())
            })
            .unwrap_or(false)
        },
        "submitted snippet Tab from the first stop to the second",
    )
    .await;
    cx.update(|_, cx| cx.quit()).ok();
}

fn snippet_frame(
    view: &Entity<Foundation>,
    cx: &mut gpui::AsyncWindowContext,
    key: &'static str,
    kind: tempest_ui::state::measurement::SnippetSampleKind,
) {
    use tempest_ui::state::measurement::{SNIPPET_CARETS, SnippetSampleKind};
    let view = view.clone();
    cx.update(|window, _| {
        window.on_next_frame(move |window, cx| {
            require_foreground(window);
            let previous = if matches!(kind, SnippetSampleKind::Accept) {
                None
            } else {
                let probe = view
                    .read(cx)
                    .perf_snippet_probe()
                    .filter(|probe| probe.participants == SNIPPET_CARETS && probe.stop == 0)
                    .unwrap_or_else(|| fail("live first snippet stop at every caret before input"));
                Some(probe.stamp.version)
            };
            let started = measurement::now();
            window.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
            let probe = view.read(cx).perf_snippet_probe();
            if matches!(kind, SnippetSampleKind::Keystroke)
                && probe
                    .as_ref()
                    .is_some_and(|probe| Some(probe.stamp.version) == previous)
            {
                fail("snippet key must edit its document");
            }
            if !measurement::record(|m| m.stage_snippet_sample(kind, probe, started))
                .unwrap_or(false)
            {
                fail("live snippet session at every caret with the expected stop");
            }
        });
    })
    .expect("snippet input frame");
}

#[cfg(test)]
mod completion_tests {
    #[test]
    fn every_completion_stroke_keeps_a_non_empty_query() {
        let mut query = String::from("a");
        for key in 0..200 {
            match super::completion_stroke(key) {
                "backspace" => {
                    query.pop();
                }
                stroke => query.push_str(stroke),
            }
            assert_eq!(query, if key % 2 == 0 { "ad" } else { "a" });
        }
    }
}

fn picker_result_stroke(key: usize) -> (bool, &'static str) {
    // Type checker, erase back to c, then replace with t and type/erase tsc.
    // Keep one character on every backspace so every sample runs the matcher.
    const STROKES: [&str; 18] = [
        "c",
        "h",
        "e",
        "c",
        "k",
        "e",
        "r",
        "backspace",
        "backspace",
        "backspace",
        "backspace",
        "backspace",
        "backspace",
        "t",
        "s",
        "c",
        "backspace",
        "backspace",
    ];
    let step = key % STROKES.len();
    (step == 0 || step == 13, STROKES[step])
}

fn picker_result_frame(window: &mut Window, key: usize) {
    window.on_next_frame(move |window, cx| {
        require_foreground(window);
        let (replace, stroke) = picker_result_stroke(key);
        if replace {
            window.dispatch_keystroke(gpui::Keystroke::parse("cmd-a").unwrap(), cx);
        }
        window.dispatch_keystroke(gpui::Keystroke::parse(stroke).unwrap(), cx);
    });
}

#[cfg(test)]
mod tests {
    use super::{CompletionWait, find_result_stroke, picker_result_stroke, trust_folder_for_scene};

    #[test]
    fn only_fold_editor_view_and_postfix_disable_code_vision() {
        let disabled: Vec<_> = tempest_ui::state::scenes::SCENES
            .iter()
            .map(|scene| scene.name)
            .filter(|scene| super::code_vision_off_for(scene))
            .collect();
        assert_eq!(disabled, ["perf-fold", "perf-editor-view", "perf-postfix"]);
    }

    #[test]
    fn large_untracked_edit_latency_includes_pre_frame_stall() {
        use super::{Duration, Foundation, Instant, measurement, schedule_large_untracked_edit};
        use tempest_ui::{state::theme::Appearance, theme_adapter};

        const CHILD: &str = "TEMPEST_TEST_LARGE_UNTRACKED_STALL";
        const STALL: Duration = Duration::from_millis(200);
        // Measurement is process-global, so run the headless window in isolation.
        if std::env::var_os(CHILD).is_none() {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "perf_driver::tests::large_untracked_edit_latency_includes_pre_frame_stall",
                ])
                .env(CHILD, "1")
                .env("TEMPEST_MEASURE", "1")
                .env("TEMPEST_SCENE", "perf-large-untracked")
                .env_remove("TEMPEST_PROCESS_START_NS")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr),
            );
            return;
        }

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("README.md");
        std::fs::write(&path, "Edit this line.\n").unwrap();

        measurement::init(Instant::now());
        let mut cx = gpui::TestAppContext::single();
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(theme_adapter::ThemeAdapter::new(Appearance::Dark));
            theme_adapter::register_fonts(app);
        });
        let window = cx.add_window(Foundation::new);
        window
            .update(&mut cx, |view, window, cx| {
                window.activate_window();
                view.open_document(path, cx);
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(&mut cx, |view, window, cx| {
                assert!(window.is_window_active());
                assert!(view.documents_ready());
                view.focus_editor(window, cx);
            })
            .unwrap();

        let mut visual = gpui::VisualTestContext::from_window(window.into(), &cx);
        visual.update(|window, app| {
            window.draw(app).clear(app);
            schedule_large_untracked_edit(window, 0);
            std::thread::sleep(STALL);
        });
        visual.update(|window, app| {
            assert!(window.simulate_next_frame(app) > 0);
            // Simulating the callback does not present the frame. Submit the
            // actual editor draw through the production measurement path.
            let draw_start = measurement::now();
            window.draw(app).clear(app);
            let presented = measurement::now();
            measurement::record(|m| m.submitted(draw_start, presented, None, None)).unwrap();
        });
        let edits =
            measurement::record(|m| m.large_untracked.as_ref().unwrap().typing_edits.clone())
                .unwrap();
        let [[started, _, presented]] = edits.as_slice() else {
            panic!("expected one presented editor edit, got {edits:?}");
        };
        let latency_ms = presented - started;
        assert!(
            latency_ms >= STALL.as_secs_f64() * 1000.,
            "recorded edit latency {latency_ms:.2} ms omitted the {STALL:?} pre-frame stall"
        );
    }

    #[test]
    fn only_completion_git_log_and_postfix_trust_their_perf_folders() {
        let trusted: Vec<_> = tempest_ui::state::scenes::SCENES
            .iter()
            .map(|scene| scene.name)
            .filter(|scene| scene.starts_with("perf-") && trust_folder_for_scene(scene))
            .collect();
        assert_eq!(trusted, ["perf-completion", "perf-git-log", "perf-postfix"]);
    }

    #[test]
    fn only_server_readiness_labels_a_completion_timeout_not_run() {
        // The native scenario exits the process on timeout. Check which
        // descriptions it passes to the waits as well as their wording.
        let (_, scenario) = include_str!("perf_driver.rs")
            .split_once("async fn run_completion(")
            .unwrap();
        let (scenario, _) = scenario.split_once("#[cfg(test)]").unwrap();
        let mut wait_descriptions = scenario.split("language_wait(").skip(1).map(|call| {
            call.split_once(".await;")
                .unwrap()
                .0
                .trim_end()
                .trim_end_matches(')')
                .trim_end()
                .lines()
                .last()
                .unwrap()
                .trim()
        });
        assert_eq!(
            wait_descriptions.next(),
            Some("CompletionWait::ServerReadiness.description(),")
        );
        assert_eq!(
            wait_descriptions.next(),
            Some("CompletionWait::List.description(),")
        );
        assert!(
            CompletionWait::ServerReadiness
                .description()
                .starts_with("NOT RUN: ")
        );
        assert_eq!(
            CompletionWait::List.description(),
            "completion server did not return a list within the scenario limit"
        );
    }

    #[derive(Default)]
    struct CompletionProbe {
        rows: std::collections::VecDeque<tempest_ui::measurement::CompletionState>,
        seen: Vec<(u64, bool, bool)>,
        steps: Vec<&'static str>,
        report: tempest_ui::state::measurement::Measurement,
    }

    impl super::InformationalCompletion for CompletionProbe {
        fn retrigger(&mut self) -> Result<Option<u64>, String> {
            self.steps.push("retrigger");
            Ok(Some(17))
        }

        async fn wait_for_row(
            &mut self,
            ready: impl Fn(Option<tempest_ui::measurement::CompletionState>) -> bool,
        ) -> Result<(), String> {
            self.steps.push("wait for row");
            while let Some(row) = self.rows.pop_front() {
                self.seen.push((row.list, row.visible, row.resolved));
                if ready(Some(row)) {
                    return Ok(());
                }
            }
            Err("timed out waiting for a resolved row".into())
        }

        fn accept(&mut self) -> Result<(), String> {
            self.steps.push("accept");
            Ok(())
        }

        async fn wait_for_submission(&mut self) -> Result<(), String> {
            self.steps.push("wait for submission");
            Ok(())
        }

        fn finish(&mut self, failure: Option<String>) {
            self.steps.push("finish");
            self.report.completion_informational_failure = failure;
        }
    }

    fn run_completion_probe(probe: &mut CompletionProbe) {
        use std::{
            future::Future,
            task::{Context, Poll, Waker},
        };

        let mut run = std::pin::pin!(super::run_informational_completion(probe));
        assert_eq!(
            run.as_mut().poll(&mut Context::from_waker(Waker::noop())),
            Poll::Ready(())
        );
    }

    #[test]
    fn informational_completion_accept_retriggers_and_waits_for_a_fresh_resolved_list() {
        let offered = [
            (17, true, true),
            (18, false, true),
            (18, true, false),
            (18, true, true),
        ];
        let mut probe = CompletionProbe {
            rows: offered
                .into_iter()
                .map(
                    |(list, visible, resolved)| tempest_ui::measurement::CompletionState {
                        list,
                        visible,
                        resolved,
                        revision: 1,
                        item_count: 1,
                    },
                )
                .collect(),
            ..Default::default()
        };
        run_completion_probe(&mut probe);
        assert_eq!(probe.seen, offered);
        assert_eq!(
            probe.steps,
            [
                "retrigger",
                "wait for row",
                "accept",
                "wait for submission",
                "finish"
            ]
        );
        assert_eq!(probe.report.completion_informational_failure, None);
    }

    #[test]
    fn informational_completion_failure_preserves_the_gated_record() {
        use tempest_ui::state::measurement::CompletionSample;

        let mut probe = CompletionProbe::default();
        for (index, phase) in probe.report.completion_phases.iter_mut().enumerate() {
            phase.complete = true;
            phase.samples.push(CompletionSample {
                revision: 1,
                ms: 2.0 + index as f64,
            });
        }
        run_completion_probe(&mut probe);
        assert_eq!(probe.steps, ["retrigger", "wait for row", "finish"]);
        assert_eq!(
            probe.report.completion_informational_failure.as_deref(),
            Some("timed out waiting for a resolved row")
        );
        let [typing, filter] = &probe.report.completion_phases;
        assert!(typing.complete && filter.complete);
        assert_eq!(typing.samples[0].ms, 2.0);
        assert_eq!(filter.samples[0].ms, 3.0);
    }

    #[test]
    fn native_informational_completion_failure_returns_with_the_gated_record() {
        use super::{InformationalCompletion, NativeInformationalCompletion};
        use std::{process::Command, time::Instant};
        use tempest_ui::{
            foundation::Foundation,
            measurement,
            state::{measurement::CompletionSample, theme::Appearance},
            theme_adapter,
        };

        const CHILD: &str = "TEMPEST_TEST_NATIVE_COMPLETION_FINISH";
        const FINISHED: &str = "native informational finish returned with the gated record";
        if std::env::var_os(CHILD).is_none() {
            // Run the actual finish path out of process so a hard exit fails only this test.
            let output = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "perf_driver::tests::native_informational_completion_failure_returns_with_the_gated_record",
                    "--nocapture",
                ])
                .env(CHILD, "1")
                .env("TEMPEST_MEASURE", "1")
                .env_remove("TEMPEST_PROCESS_START_NS")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && stdout.lines().any(|line| line == FINISHED),
                "native informational finish did not return: {}\n{stdout}\n{}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }

        measurement::init(Instant::now());
        measurement::record(|m| {
            for (phase, ms) in m.completion_phases.iter_mut().zip([2.0, 3.0]) {
                phase.complete = true;
                phase.samples.push(CompletionSample { revision: 1, ms });
            }
        })
        .unwrap();

        let mut cx = gpui::TestAppContext::single();
        cx.skip_drawing();
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_global(theme_adapter::ThemeAdapter::new(Appearance::Dark));
        });
        let window = cx.add_window(Foundation::new);
        let (view, mut cx) = window
            .update(&mut cx, |_, window, cx| (cx.entity(), window.to_async(cx)))
            .unwrap();
        let reason = "resolved completion row for informational accept";
        NativeInformationalCompletion {
            view: &view,
            cx: &mut cx,
            deadline: Instant::now(),
        }
        .finish(Some(reason.into()));

        measurement::record(|m| {
            assert_eq!(m.completion_informational_failure.as_deref(), Some(reason));
            let [typing, filter] = &m.completion_phases;
            assert!(typing.complete && filter.complete);
            assert_eq!(typing.samples[0].ms, 2.0);
            assert_eq!(filter.samples[0].ms, 3.0);
        })
        .unwrap();
        println!("{FINISHED}");
    }

    #[test]
    fn every_gated_find_key_leaves_a_nonempty_changed_query() {
        let mut query = String::new();
        let mut queries = Vec::new();
        for key in 0..100 {
            let before = query.clone();
            let (replace, stroke) = find_result_stroke(key);
            if replace {
                query.clear();
            }
            if stroke == "backspace" {
                assert!(query.pop().is_some());
            } else {
                query.push_str(stroke);
            }
            assert!(!query.is_empty(), "empty find query at {key}");
            assert_ne!(query, before, "unchanged find query at {key}");
            queries.push(query.clone());
        }
        for required in ["a", "interface", "zzz"] {
            assert!(
                queries.iter().any(|query| query == required),
                "missing query {required}"
            );
        }
    }

    #[test]
    fn every_gated_result_key_matches_a_nonempty_changed_query() {
        let mut query = String::new();
        let mut queries = Vec::new();
        for key in 0..100 {
            let previous = query.clone();
            let (replace, stroke) = picker_result_stroke(key);
            if replace {
                query.clear();
            }
            if stroke == "backspace" {
                query.pop();
            } else {
                query.push_str(stroke);
            }
            assert!(!query.is_empty(), "empty query at gated sample {key}");
            assert_ne!(query, previous, "unchanged query at gated sample {key}");
            queries.push(query.clone());
        }
        assert!(
            queries
                .windows(7)
                .any(|queries| queries == ["c", "ch", "che", "chec", "check", "checke", "checker"])
        );
        assert!(
            queries
                .windows(7)
                .any(|queries| queries == ["checker", "checke", "check", "chec", "che", "ch", "c"])
        );
        assert!(
            queries
                .windows(3)
                .any(|queries| queries == ["t", "ts", "tsc"])
        );
    }

    #[test]
    fn the_in_memory_driver_routes_perf_power_save_to_its_workload() {
        use super::{InMemoryWorkload, in_memory_workload, run_power_save};

        let scene = tempest_ui::state::scenes::find("perf-power-save").unwrap();
        assert_eq!(scene.steps, &[tempest_ui::state::scenes::Step::ShowShell]);
        assert!(!scene.tree_required && !scene.tooltip_required);
        let run = in_memory_workload(scene.name).expect("in-memory Power Save driver");
        assert!(std::ptr::fn_addr_eq(
            run,
            run_power_save as InMemoryWorkload
        ));
    }
}

async fn run_carets(
    view: Entity<Foundation>,
    cx: &mut gpui::AsyncWindowContext,
    deadline: Instant,
) {
    let root = std::path::PathBuf::from(std::env::args_os().nth(1).expect("perf fixture root"));
    let source = std::fs::read_to_string(root.join("src/compiler/checker.ts"))
        .expect("pinned checker source")
        .replace("\r\n", "\n");
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let seed = source
        .match_indices("type")
        .find(|(i, _)| {
            !source[..*i].chars().next_back().is_some_and(word)
                && !source[*i + "type".len()..].chars().next().is_some_and(word)
        })
        .map(|(i, _)| i)
        .expect("common identifier in pinned checker");
    for phase in 0..3 {
        cx.update(|window, cx| {
            require_foreground(window);
            if phase == 2 {
                // Replacement of the selected word is isolated from subsequent
                // typing. Restore both groups before the capped phase.
                for _ in 0..2 {
                    window.dispatch_keystroke(gpui::Keystroke::parse("cmd-z").unwrap(), cx);
                }
            }
            window.dispatch_keystroke(gpui::Keystroke::parse("escape").unwrap(), cx);
            view.update(cx, |view, cx| {
                view.focus_editor(window, cx);
                view.select_at(if phase == 0 { 0 } else { seed }, false, false, cx);
            });
            if phase == 0 {
                for _ in 0..99 {
                    window.dispatch_keystroke(gpui::Keystroke::parse("alt-cmd-down").unwrap(), cx);
                }
            } else if phase == 1 {
                for _ in 0..100 {
                    window.dispatch_keystroke(gpui::Keystroke::parse("cmd-d").unwrap(), cx);
                }
            } else {
                window.dispatch_keystroke(gpui::Keystroke::parse("shift-cmd-l").unwrap(), cx);
            }
            let count = view.read(cx).editor_selection_count();
            if count != if phase == 2 { 1000 } else { 100 } {
                fail("live selection count for caret phase");
            }
            caret_frame(window, view.clone(), phase, 0);
        })
        .expect("caret phase window");
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(2))
                .await;
            let count = measurement::record(|m| m.caret_phases[phase].samples.len()).unwrap_or(0);
            if count >= if phase == 2 { 50 } else { 100 } {
                break;
            }
            if Instant::now() >= deadline {
                fail("submitted keys in each caret phase");
            }
        }
        measurement::record(|m| m.caret_phase = None);
    }
    cx.update(|_, cx| cx.quit()).ok();
}
fn caret_frame(window: &mut Window, view: Entity<Foundation>, phase: usize, key: usize) {
    window.on_next_frame(move |window, cx| {
        require_foreground(window);
        let count = view.read(cx).editor_selection_count();
        measurement::record(|m| m.caret_phase = Some((phase, count)));
        let stroke = if key.is_multiple_of(2) {
            "a"
        } else {
            "backspace"
        };
        window.dispatch_keystroke(gpui::Keystroke::parse(stroke).unwrap(), cx);
        if key + 1 < if phase == 2 { 50 } else { 100 } {
            caret_frame(window, view, phase, key + 1);
        }
    });
}

fn find_result_stroke(key: usize) -> (bool, &'static str) {
    // A capped one-letter query, a few-hundred-hit word, then a no-hit word.
    const STROKES: [&str; 23] = [
        "a",
        "i",
        "n",
        "t",
        "e",
        "r",
        "f",
        "a",
        "c",
        "e",
        "backspace",
        "backspace",
        "backspace",
        "backspace",
        "backspace",
        "backspace",
        "backspace",
        "backspace",
        "z",
        "z",
        "z",
        "backspace",
        "backspace",
    ];
    let step = key % STROKES.len();
    (matches!(step, 0 | 1 | 18), STROKES[step])
}

fn find_result_frame(window: &mut Window, key: usize) {
    window.on_next_frame(move |window, cx| {
        require_foreground(window);
        let (replace, stroke) = find_result_stroke(key);
        if replace {
            window.dispatch_keystroke(gpui::Keystroke::parse("cmd-a").unwrap(), cx);
        }
        window.dispatch_keystroke(gpui::Keystroke::parse(stroke).unwrap(), cx);
    });
}

fn find_frame(window: &mut Window, key: usize) {
    window.on_next_frame(move |window, cx| {
        require_foreground(window);
        window.dispatch_keystroke(
            gpui::Keystroke::parse(if key.is_multiple_of(2) {
                "a"
            } else {
                "backspace"
            })
            .unwrap(),
            cx,
        );
        if key + 1 < 100 {
            find_frame(window, key + 1);
        }
    });
}

async fn wait_find_samples(
    cx: &mut gpui::AsyncWindowContext,
    phase: tempest_ui::state::measurement::FindPhaseKind,
    count: usize,
    deadline: Instant,
) {
    use tempest_ui::state::measurement::FindPhaseKind;
    loop {
        cx.background_executor()
            .timer(Duration::from_millis(2))
            .await;
        let found = measurement::record(|m| match phase {
            FindPhaseKind::Field => m.find_phases[0].keystroke_samples.len(),
            FindPhaseKind::Results => m.find_phases[1].result_samples.len(),
            FindPhaseKind::Editor => m.find_phases[2].keystroke_samples.len(),
            FindPhaseKind::Huge => m.find_huge_results_samples.len(),
        })
        .unwrap_or(0);
        if found >= count {
            return;
        }
        if Instant::now() >= deadline {
            fail("find phase samples");
        }
    }
}

async fn run_find(view: Entity<Foundation>, cx: &mut gpui::AsyncWindowContext, deadline: Instant) {
    use tempest_ui::state::measurement::FindPhaseKind;
    cx.update(|window, cx| {
        require_foreground(window);
        for stroke in ["cmd-f", "cmd-a", "backspace"] {
            window.dispatch_keystroke(gpui::Keystroke::parse(stroke).unwrap(), cx);
        }
        measurement::record(|m| m.find_phase = Some(FindPhaseKind::Field));
        find_frame(window, 0);
    })
    .expect("find field phase");
    wait_find_samples(cx, FindPhaseKind::Field, 100, deadline).await;
    measurement::record(|m| m.find_phase = Some(FindPhaseKind::Results));
    for key in 0..100 {
        cx.update(|window, _| find_result_frame(window, key))
            .expect("find result frame");
        wait_find_samples(cx, FindPhaseKind::Results, key + 1, deadline).await;
    }
    cx.update(|window, cx| {
        require_foreground(window);
        measurement::record(|m| {
            m.find_phase = None;
            m.find_match_count = 0;
        });
        for stroke in ["cmd-a", "a"] {
            window.dispatch_keystroke(gpui::Keystroke::parse(stroke).unwrap(), cx);
        }
    })
    .expect("capped find query");
    loop {
        cx.background_executor()
            .timer(Duration::from_millis(2))
            .await;
        if measurement::record(|m| m.find_match_count >= 20_000).unwrap_or(false) {
            break;
        }
        if Instant::now() >= deadline {
            fail("capped find query before editor phase");
        }
    }
    cx.update(|window, cx| {
        require_foreground(window);
        view.update(cx, |view, cx| {
            view.focus_editor(window, cx);
            view.select_at(0, false, false, cx);
        });
        measurement::record(|m| m.find_phase = Some(FindPhaseKind::Editor));
        find_frame(window, 0);
    })
    .expect("find-open editor phase");
    wait_find_samples(cx, FindPhaseKind::Editor, 100, deadline).await;
    measurement::record(|m| m.find_phase = None);
    for line_start in [false, true] {
        cx.update(|window, cx| {
            require_foreground(window);
            let strokes: &[&str] = if line_start {
                &[
                    "alt-cmd-f",
                    "alt-cmd-r",
                    "cmd-a",
                    "^",
                    "tab",
                    "cmd-a",
                    "/",
                    "/",
                    "space",
                ]
            } else {
                &[
                    "alt-cmd-f",
                    "cmd-a",
                    "c",
                    "o",
                    "n",
                    "s",
                    "t",
                    "tab",
                    "cmd-a",
                    "l",
                    "e",
                    "t",
                ]
            };
            for stroke in strokes {
                window.dispatch_keystroke(gpui::Keystroke::parse(stroke).unwrap(), cx);
            }
            let view = view.clone();
            // The next frame installs the open replace row's action handlers.
            window.on_next_frame(move |window, cx| {
                require_foreground(window);
                measurement::record(|m| m.replace_match_count = 0);
                let started = Instant::now();
                window.dispatch_keystroke(gpui::Keystroke::parse("alt-cmd-enter").unwrap(), cx);
                let apply_ms = started.elapsed().as_secs_f64() * 1000.;
                let match_count = measurement::record(|m| m.replace_match_count).unwrap_or(0);
                if match_count == 0 {
                    fail("replace-all matched nothing");
                }
                view.update(cx, |view, cx| view.focus_editor(window, cx));
                let started = Instant::now();
                window.dispatch_keystroke(gpui::Keystroke::parse("cmd-z").unwrap(), cx);
                let reading = tempest_ui::state::measurement::ReplaceTiming {
                    apply_ms,
                    undo_ms: started.elapsed().as_secs_f64() * 1000.,
                    match_count,
                };
                measurement::record(|m| {
                    if line_start {
                        m.replace_all_line_start = Some(reading);
                    } else {
                        m.replace_all = Some(reading);
                    }
                });
            });
        })
        .expect("replace-all reading");
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(2))
                .await;
            if measurement::record(|m| {
                if line_start {
                    m.replace_all_line_start.is_some()
                } else {
                    m.replace_all.is_some()
                }
            })
            .unwrap_or(false)
            {
                break;
            }
            if Instant::now() >= deadline {
                fail("replace-all reading");
            }
        }
    }
    measurement::memory("find-huge-before");
    measurement::record(|m| {
        m.find_huge_resident_before_mb = m.memory.last().map(|mark| mark.resident_mb)
    });
    cx.update(|window, cx| {
        require_foreground(window);
        view.update(cx, |view, cx| {
            view.open_document(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../fixtures/ts-sample/perf/huge.js"),
                cx,
            )
        });
    })
    .expect("huge find document");
    loop {
        cx.background_executor()
            .timer(Duration::from_millis(2))
            .await;
        if measurement::record(|m| {
            m.files
                .iter()
                .any(|file| file.path.ends_with("/perf/huge.js") && file.text.is_some())
        })
        .unwrap_or(false)
        {
            break;
        }
        if Instant::now() >= deadline {
            fail("submitted huge find document");
        }
    }
    cx.update(|window, cx| {
        require_foreground(window);
        for stroke in ["cmd-f", "cmd-a", "backspace"] {
            window.dispatch_keystroke(gpui::Keystroke::parse(stroke).unwrap(), cx);
        }
        measurement::record(|m| m.find_phase = Some(FindPhaseKind::Huge));
    })
    .expect("huge find field");
    for key in 0..100 {
        cx.update(|window, _| find_result_frame(window, key))
            .expect("huge find result frame");
        wait_find_samples(cx, FindPhaseKind::Huge, key + 1, deadline).await;
    }
    measurement::record(|m| m.find_phase = None);
    cx.update(|window, cx| {
        require_foreground(window);
        view.update(cx, |view, cx| {
            view.focus_editor(window, cx);
            view.select_at(0, false, false, cx);
        });
        // No frame or executor park between the edit and Enter: the marks are stale.
        for stroke in ["x", "cmd-f"] {
            window.dispatch_keystroke(gpui::Keystroke::parse(stroke).unwrap(), cx);
        }
        let started = Instant::now();
        window.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), cx);
        measurement::record(|m| {
            m.find_next_sync_huge_ms = Some(started.elapsed().as_secs_f64() * 1000.)
        });
    })
    .expect("synchronous huge find navigation");
    measurement::memory("find-huge-after");
    measurement::record(|m| {
        m.find_huge_resident_after_mb = m.memory.last().map(|mark| mark.resident_mb)
    });
    let scope_match = cx
        .background_executor()
        .spawn(async { tempest_ui::scopes_perf::measure() })
        .await;
    measurement::record(|m| m.scope_match = Some(scope_match));
    cx.update(|_, cx| cx.quit()).ok();
}

fn usage_stroke(key: usize) -> (&'static str, usize) {
    if key.is_multiple_of(2) {
        ("down", 1)
    } else {
        ("up", 0)
    }
}
fn usage_positions(text: &str) -> Option<[usize; 2]> {
    let needle = "                    if (containerKind === SyntaxKind.InterfaceDeclaration && heritageKind === SyntaxKind.ExtendsKeyword) {";
    let first = text.find(needle)?;
    let next = first + text[first..].find('\n')? + 1;
    let second = &text[next..text[next..].find('\n')? + next];
    // The same visual column lies strictly inside both fixed identifier tokens.
    (second.find("Diagnostics") == Some(45)).then_some([first + 46, next + 46])
}
fn usage_ready(
    state: &measurement::LanguageState,
    head: usize,
    requests: u64,
    applied: usize,
    before: usize,
) -> bool {
    applied > before
        && state.head == head
        && state.answered
        && state.range_count >= 1000
        && state.requests >= requests
}
#[derive(Clone, Copy, Debug)]
enum LanguagePhase {
    Readiness,
    Signature,
    Usage,
    KeptUsage,
    Structure,
    WorkspaceSymbol,
    Hover,
}

impl LanguagePhase {
    fn spec(self) -> (&'static str, u64) {
        match self {
            Self::Readiness => ("readiness/adoption", 60),
            Self::Signature => ("signature", 30),
            Self::Usage => ("usage", 90),
            Self::KeptUsage => ("kept-usage", 15),
            Self::Structure => ("structure", 30),
            Self::WorkspaceSymbol => ("workspace-symbol", 30),
            Self::Hover => ("hover", 30),
        }
    }

    fn begin(self, now: impl FnOnce() -> Instant) -> LanguageBudget {
        LanguageBudget {
            phase: self,
            until: now() + Duration::from_secs(self.spec().1),
        }
    }

    fn start(self) -> LanguageBudget {
        let budget = self.begin(Instant::now);
        budget.record("begin");
        budget
    }
}

#[derive(Clone, Copy)]
struct LanguageBudget {
    phase: LanguagePhase,
    until: Instant,
}

impl LanguageBudget {
    fn overrun(self, now: Instant, waiting: &str) -> Option<String> {
        (now >= self.until).then(|| format!("phase {}: {waiting}", self.phase.spec().0))
    }

    fn record(self, event: &str) {
        eprintln!(
            "tempest-perf-language-phase {} {event} at_ms={:.6}",
            self.phase.spec().0,
            measurement::now()
        );
    }
}

enum WaitBudget {
    Scenario(Instant),
    Language(LanguageBudget),
}

impl From<Instant> for WaitBudget {
    fn from(until: Instant) -> Self {
        Self::Scenario(until)
    }
}

impl From<LanguageBudget> for WaitBudget {
    fn from(budget: LanguageBudget) -> Self {
        Self::Language(budget)
    }
}

impl WaitBudget {
    fn overrun(&self, waiting: &str) -> Option<String> {
        let now = Instant::now();
        match self {
            Self::Scenario(until) => (now >= *until).then(|| waiting.to_owned()),
            Self::Language(budget) => budget.overrun(now, waiting),
        }
    }

    fn check(&self, waiting: &str) {
        if let Some(overrun) = self.overrun(waiting) {
            fail(&overrun);
        }
    }
}

async fn language_wait(
    view: &Entity<Foundation>,
    cx: &mut gpui::AsyncWindowContext,
    budget: impl Into<WaitBudget>,
    ready: impl Fn(&Foundation) -> bool,
    waiting: &str,
) {
    if let Err(overrun) = wait_for_language(view, cx, budget.into(), ready, waiting).await {
        fail(&overrun);
    }
}

async fn wait_for_language(
    view: &Entity<Foundation>,
    cx: &mut gpui::AsyncWindowContext,
    budget: WaitBudget,
    ready: impl Fn(&Foundation) -> bool,
    waiting: &str,
) -> Result<(), String> {
    loop {
        cx.background_executor()
            .timer(Duration::from_millis(2))
            .await;
        if cx
            .update(|window, cx| {
                require_foreground(window);
                ready(view.read(cx))
            })
            .unwrap_or(false)
        {
            return Ok(());
        }
        if let Some(overrun) = budget.overrun(waiting) {
            return Err(overrun);
        }
    }
}
fn language_keys(
    window: &mut Window,
    phase: tempest_ui::state::measurement::LanguagePhaseKind,
    key: usize,
) {
    window.on_next_frame(move |window, cx| {
        use tempest_ui::state::measurement::LanguagePhaseKind;
        require_foreground(window);
        measurement::record(|m| m.language_phase = Some(phase));
        let stroke = match (phase, key.is_multiple_of(2)) {
            (LanguagePhaseKind::Signature, true) => "a",
            (LanguagePhaseKind::Signature, false) => "backspace",
            (LanguagePhaseKind::Symbol, true) => "a",
            (LanguagePhaseKind::Symbol, false) => "backspace",
            (_, true) => "right",
            (_, false) => "left",
        };
        window.dispatch_keystroke(gpui::Keystroke::parse(stroke).unwrap(), cx);
        if key + 1 < 100 {
            language_keys(window, phase, key + 1);
        }
    });
}
fn hover_sweep(window: &mut Window, view: Entity<Foundation>, index: usize) {
    window.on_next_frame(move |window, cx| {
        require_foreground(window);
        let arranged = view.update(cx, |v, cx| {
            v.arrange_language_hover(measurement::HoverProbe::Pointer(index), window, cx)
        });
        let measurement::HoverArrangement::Pointer(position) = arranged else {
            fail("pointer point on visible editor text");
        };
        window.dispatch_event(
            PlatformInput::MouseMove(gpui::MouseMoveEvent {
                position,
                ..Default::default()
            }),
            cx,
        );
        measurement::record(|m| {
            m.hover_sweep_points += 1;
            m.hover_sweep_last_point = measurement::now();
        });
        view.update(cx, |_, cx| cx.notify());
        if index + 1 < 200 {
            hover_sweep(window, view, index + 1);
        }
    });
}

async fn run_language(
    view: Entity<Foundation>,
    cx: &mut gpui::AsyncWindowContext,
    readiness: LanguageBudget,
) {
    use tempest_ui::state::measurement::LanguagePhaseKind;
    loop {
        cx.background_executor()
            .timer(Duration::from_millis(2))
            .await;
        let (settled, progress_seen) = cx
            .update(|window, cx| {
                require_foreground(window);
                let view = view.read(cx);
                (
                    view.language_server_settled(),
                    view.language_server_progress_seen(),
                )
            })
            .expect("language server readiness state");
        // A connection can appear before the initial project progress begins.
        let progress_end = settled && progress_seen;
        if progress_end {
            break;
        }
        if let Some(overrun) = readiness.overrun(Instant::now(), "initial server readiness") {
            eprintln!(
                "tempest-perf-language-readiness settled={settled} progress_seen={progress_seen} progress_end={progress_end}"
            );
            fail(&overrun);
        }
    }
    readiness.record("end");
    let phase = LanguagePhase::Signature.start();
    let root = std::path::PathBuf::from(std::env::args_os().nth(1).unwrap());
    let text = std::fs::read_to_string(root.join("src/compiler/checker.ts"))
        .expect("pinned language fixture")
        .replace("\r\n", "\n");
    let call = text.find("Debug.assert(").expect("fixed signature call") + "Debug.assert(".len();
    let positions = usage_positions(&text).expect("fixed adjacent identifiers");
    cx.update(|window, cx| {
        require_foreground(window);
        view.update(cx, |v, cx| {
            v.focus_editor(window, cx);
            v.select_at(call, false, false, cx);
        });
    })
    .expect("signature caret");
    // A window action reaches only the listeners of the last drawn frame.
    loop {
        cx.background_executor()
            .timer(Duration::from_millis(2))
            .await;
        if cx
            .update(|window, cx| {
                require_foreground(window);
                window.is_action_available(&tempest_ui::actions::SignatureHelp, cx)
            })
            .unwrap_or(false)
        {
            break;
        }
        WaitBudget::Language(phase).check("signature help action available");
    }
    cx.update(|window, cx| {
        require_foreground(window);
        window.dispatch_action(Box::new(tempest_ui::actions::SignatureHelp), cx);
    })
    .expect("signature action");
    language_wait(
        &view,
        cx,
        phase,
        |v| {
            v.language_feature_state(0)
                .is_some_and(|s| s.signature_showing)
                && measurement::record(|m| m.signature_panel_visible).unwrap_or(false)
        },
        "signature answer and popup paint",
    )
    .await;
    cx.update(|window, _| language_keys(window, LanguagePhaseKind::Signature, 0))
        .ok();
    language_wait(
        &view,
        cx,
        phase,
        |_| measurement::record(|m| m.language_phases[0].samples.len() >= 100).unwrap_or(false),
        "signature submitted frames",
    )
    .await;
    let visible = measurement::record(|m| m.language_phases[0].popup_visible_frames).unwrap_or(0);
    if visible < 90 {
        fail("signature popup visible on fewer than 90 percent of sampled frames");
    }
    phase.record("end");
    let phase = LanguagePhase::Usage.start();
    let initial_paints = measurement::record(|m| m.usage_apply_ms.len()).unwrap_or(0);
    cx.update(|window, cx| {
        measurement::record(|m| m.language_phase = None);
        window.dispatch_keystroke(gpui::Keystroke::parse("escape").unwrap(), cx);
        view.update(cx, |v, cx| v.select_at(positions[0], false, false, cx));
    })
    .ok();
    language_wait(
        &view,
        cx,
        phase,
        |v| {
            v.language_feature_state(positions[1]).is_some_and(|s| {
                usage_ready(
                    &s,
                    positions[0],
                    0,
                    measurement::record(|m| m.usage_apply_ms.len()).unwrap_or(0),
                    initial_paints,
                )
            })
        },
        "1000 ranges for the first fixed identifier",
    )
    .await;
    let baseline = cx
        .update(|_, cx| {
            let state = view.read(cx).language_feature_state(positions[1]).unwrap();
            if state.contains_other {
                fail("fixed identifiers share a highlight range");
            }
            state.requests
        })
        .unwrap();
    for key in 0..100 {
        let applied_before = measurement::record(|m| m.usage_apply_ms.len()).unwrap_or(0);
        let (stroke, target) = usage_stroke(key);
        cx.update(|window, _| {
            window.on_next_frame(move |window, cx| {
                require_foreground(window);
                measurement::record(|m| m.language_phase = Some(LanguagePhaseKind::Usage));
                window.dispatch_keystroke(gpui::Keystroke::parse(stroke).unwrap(), cx);
            })
        })
        .ok();
        language_wait(
            &view,
            cx,
            phase,
            |v| {
                v.language_feature_state(positions[1 - target])
                    .is_some_and(|s| {
                        usage_ready(
                            &s,
                            positions[target],
                            baseline + key as u64 + 1,
                            measurement::record(|m| m.usage_apply_ms.len()).unwrap_or(0),
                            applied_before,
                        )
                    })
            },
            "1000 ranges in the fixed identifier answer",
        )
        .await;
        cx.update(|_, cx| {
            let state = view
                .read(cx)
                .language_feature_state(positions[1 - target])
                .unwrap();
            if state.contains_other {
                fail("identifier answer includes the other caret");
            }
            measurement::record(|m| {
                m.language_usage_answer(target, state.range_count, state.requests - baseline)
            });
        })
        .ok();
    }
    language_wait(
        &view,
        cx,
        phase,
        |_| measurement::record(|m| m.language_phases[1].samples.len() >= 100).unwrap_or(false),
        "usage selection submitted frames",
    )
    .await;
    phase.record("end");
    let phase = LanguagePhase::KeptUsage.start();
    let kept_requests = cx
        .update(|window, cx| {
            let count = view.read(cx).language_feature_state(0).unwrap().requests;
            measurement::record(|m| m.language_phase = None);
            language_keys(window, LanguagePhaseKind::Kept, 0);
            count
        })
        .unwrap();
    language_wait(
        &view,
        cx,
        phase,
        |_| measurement::record(|m| m.language_phases[2].samples.len() >= 100).unwrap_or(false),
        "kept usage submitted frames",
    )
    .await;
    cx.update(|_, cx| {
        if view.read(cx).language_feature_state(0).unwrap().requests != kept_requests {
            fail("kept usage keys sent requests");
        }
        measurement::record(|m| m.language_phase = None);
    })
    .ok();
    phase.record("end");
    run_language_symbol_pickers(&view, cx).await;
    let phase = LanguagePhase::Hover.start();
    let pointer_supported = cx
        .update(|window, cx| {
            view.update(cx, |v, cx| {
                v.arrange_language_hover(measurement::HoverProbe::Pointer(199), window, cx)
            })
        })
        .map(|arranged| matches!(arranged, measurement::HoverArrangement::Pointer(_)))
        .unwrap_or(false);
    if !pointer_supported {
        measurement::record(|m| {
            m.hover_not_run_reason=Some("Fewer than 200 visible text glyphs; the driver cannot place a faithful 200-point sweep.".into())
        });
        phase.record("end");
        cx.update(|_, cx| cx.quit()).ok();
        return;
    }
    cx.update(|window, cx| {
        view.update(cx, |v, cx| {
            if !matches!(
                v.arrange_language_hover(measurement::HoverProbe::Server, window, cx),
                measurement::HoverArrangement::Ready
            ) {
                fail("real hover request");
            }
        });
    })
    .ok();
    language_wait(
        &view,
        cx,
        phase,
        |_| measurement::record(|m| m.hover_show_ms.is_some()).unwrap_or(false),
        "hover server answer and painted card",
    )
    .await;
    cx.update(|window, cx| {
        view.update(cx, |v, cx| {
            if !matches!(
                v.arrange_language_hover(measurement::HoverProbe::Large, window, cx),
                measurement::HoverArrangement::Ready
            ) {
                fail("large hover arrangement");
            }
        });
    })
    .ok();
    language_wait(
        &view,
        cx,
        phase,
        |_| measurement::record(|m| m.hover_show_large_ms.is_some()).unwrap_or(false),
        "large hover painted card",
    )
    .await;
    cx.update(|window, cx| {
        window.dispatch_keystroke(gpui::Keystroke::parse("escape").unwrap(), cx);
        measurement::record(|m| {
            m.hover_sweep = true;
            m.hover_sweep_started = measurement::now();
            m.hover_sweep_points = 0;
        });
        hover_sweep(window, view.clone(), 0);
    })
    .ok();
    language_wait(
        &view,
        cx,
        phase,
        |_| measurement::record(|m| m.hover_sweep_complete()).unwrap_or(false),
        "200 pointer sweep submissions",
    )
    .await;
    measurement::record(|m| m.hover_sweep = false);
    phase.record("end");
    cx.update(|_, cx| cx.quit()).ok();
}
fn structure_stroke(key: usize) -> &'static str {
    if key.is_multiple_of(2) {
        "h"
    } else {
        "backspace"
    }
}
async fn run_language_symbol_pickers(view: &Entity<Foundation>, cx: &mut gpui::AsyncWindowContext) {
    use tempest_ui::state::measurement::LanguagePhaseKind;
    let phase = LanguagePhase::Structure.start();
    let started = measurement::now();
    cx.update(|window, cx| {
        require_foreground(window);
        window.dispatch_action(Box::new(tempest_ui::actions::FileStructure), cx);
    })
    .expect("file structure action");
    language_wait(
        view,
        cx,
        phase,
        |v| {
            v.symbol_picker_results()
                .is_some_and(|(count, query)| count > 0 && query.is_empty())
        },
        "file structure symbols",
    )
    .await;
    cx.update(|window, cx| {
        let count = view.read(cx).symbol_picker_results().unwrap().0;
        measurement::record(|m| {
            m.structure_open_ms = Some(measurement::now() - started);
            m.symbol_phases[0].symbol_count = count;
        });
        window.dispatch_keystroke(gpui::Keystroke::parse("c").unwrap(), cx);
    })
    .expect("structure query seed");
    language_wait(
        view,
        cx,
        phase,
        |v| {
            v.symbol_picker_results()
                .is_some_and(|(_, query)| query == "c")
        },
        "structure query seed results",
    )
    .await;
    for key in 0..100 {
        cx.update(|window, cx| {
            require_foreground(window);
            measurement::record(|m| m.language_phase = Some(LanguagePhaseKind::Structure));
            window.dispatch_keystroke(gpui::Keystroke::parse(structure_stroke(key)).unwrap(), cx);
        })
        .expect("structure query key");
        language_wait(
            view,
            cx,
            phase,
            |_| {
                measurement::record(|m| m.symbol_phases[0].result_samples.len() > key)
                    .unwrap_or(false)
            },
            "100 structure result samples",
        )
        .await;
    }
    phase.record("end");
    let phase = LanguagePhase::WorkspaceSymbol.start();
    cx.update(|window, cx| {
        measurement::record(|m| m.language_phase = None);
        window.dispatch_keystroke(gpui::Keystroke::parse("escape").unwrap(), cx);
        window.on_next_frame(|window, _| {
            window.on_next_frame(|window, cx| {
                window.dispatch_action(Box::new(tempest_ui::actions::GoToSymbol), cx);
            });
        });
    })
    .expect("workspace symbol action");
    language_wait(
        view,
        cx,
        phase,
        Foundation::picker_ready,
        "workspace symbol picker opens after structure closes",
    )
    .await;
    cx.update(|window, cx| window.dispatch_keystroke(gpui::Keystroke::parse("s").unwrap(), cx))
        .expect("workspace query seed");
    language_wait(
        view,
        cx,
        phase,
        |v| {
            v.symbol_picker_results()
                .is_some_and(|(_, query)| query == "s")
        },
        "workspace symbol seed results",
    )
    .await;
    cx.update(|window, _| language_keys(window, LanguagePhaseKind::Symbol, 0))
        .expect("workspace symbol keys");
    language_wait(
        view,
        cx,
        phase,
        |v| {
            v.symbol_picker_results()
                .is_some_and(|(_, query)| query == "s")
                && measurement::record(|m| {
                    m.symbol_phases[1].samples.len() >= 100
                        && !m.symbol_phases[1].result_samples.is_empty()
                })
                .unwrap_or(false)
        },
        "100 submitted symbol keys and workspace symbol results",
    )
    .await;
    cx.update(|window, cx| {
        measurement::record(|m| m.language_phase = None);
        window.dispatch_keystroke(gpui::Keystroke::parse("escape").unwrap(), cx);
    })
    .expect("close workspace symbols");
    phase.record("end");
}
#[cfg(test)]
mod language_tests {
    use super::{Duration, Instant, LanguagePhase};

    #[test]
    fn a_late_phase_leaves_the_next_phase_its_full_budget() {
        let time = std::cell::Cell::new(Instant::now());
        let usage = LanguagePhase::Usage.begin(|| time.get());
        time.set(usage.until);
        assert!(usage.overrun(time.get(), "requests").is_some());
        let kept = LanguagePhase::KeptUsage.begin(|| time.get());
        assert_eq!(kept.until - time.get(), Duration::from_secs(15));
        assert!(kept.overrun(time.get(), "frames").is_none());
    }

    #[test]
    fn an_overrun_names_its_phase() {
        for (phase, name) in [
            (LanguagePhase::Readiness, "readiness/adoption"),
            (LanguagePhase::Signature, "signature"),
            (LanguagePhase::Usage, "usage"),
            (LanguagePhase::KeptUsage, "kept-usage"),
            (LanguagePhase::Structure, "structure"),
            (LanguagePhase::WorkspaceSymbol, "workspace-symbol"),
            (LanguagePhase::Hover, "hover"),
        ] {
            let budget = phase.begin(Instant::now);
            assert!(
                budget
                    .overrun(budget.until - Duration::from_nanos(1), "endpoint")
                    .is_none()
            );
            assert_eq!(
                budget.overrun(budget.until, "endpoint").unwrap(),
                format!("phase {name}: endpoint")
            );
        }
    }
    #[test]
    fn every_gated_structure_key_leaves_a_nonempty_changed_query() {
        let mut query = String::from("c");
        for key in 0..100 {
            let previous = query.clone();
            match super::structure_stroke(key) {
                "backspace" => {
                    query.pop();
                }
                text => query.push_str(text),
            }
            assert!(!query.is_empty());
            assert_ne!(query, previous);
        }
    }
    #[test]
    fn the_usage_phase_waits_for_its_mark_paint_before_the_next_key() {
        let state = tempest_ui::measurement::LanguageState {
            signature_showing: false,
            requests: 1,
            range_count: 1200,
            answered: true,
            head: 42,
            contains_other: false,
        };
        assert!(
            !super::usage_ready(&state, 42, 1, 0, 0),
            "an answer is not yet a painted mark frame"
        );
        assert!(super::usage_ready(&state, 42, 1, 1, 0));
    }

    #[test]
    fn the_usage_phase_alternates_between_two_identifiers() {
        let text = "                    if (containerKind === SyntaxKind.InterfaceDeclaration && heritageKind === SyntaxKind.ExtendsKeyword) {\n                        error(errorLocation, Diagnostics.An_interface_cannot_extend_a_primitive_type);\n";
        let positions = super::usage_positions(text).unwrap();
        assert!(text[positions[0] - 4..].starts_with("SyntaxKind"));
        assert!(text[positions[1] - 1..].starts_with("Diagnostics"));
        let mut line = 0;
        for key in 0..100 {
            let (stroke, target) = super::usage_stroke(key);
            line = match stroke {
                "down" => line + 1,
                "up" => line - 1,
                _ => panic!("not a vertical key"),
            };
            assert_eq!(line, target);
            assert_ne!(positions[target], positions[1 - target]);
        }
        assert_eq!(line, 0);
    }
}

async fn run_git(view: &Entity<Foundation>, cx: &mut gpui::AsyncWindowContext) {
    const SAMPLES: usize = 100;
    let (document, pin) = cx
        .update(|window, cx| {
            require_foreground(window);
            view.update(cx, |view, cx| {
                view.focus_editor(window, cx);
                let pin = view
                    .begin_perf_git(cx)
                    .unwrap_or_else(|| fail("the Git marker fixture"));
                view.select_at(pin, false, false, cx);
                (view.perf_git_probe().unwrap().document, pin)
            })
        })
        .expect("Git perf window");
    language_wait(
        view,
        cx,
        Instant::now() + Duration::from_secs(10),
        |view| {
            view.perf_git_probe()
                .is_some_and(|probe| probe.fresh && probe.count >= 1000)
        },
        "at least 1000 classified Git markers",
    )
    .await;
    cx.update(|_, cx| view.read(cx).begin_perf_git_typing())
        .expect("Git typing window")
        .expect("Git typing measurement");
    for sample in 0..SAMPLES {
        let owner = view.clone();
        cx.update(|window, _| {
            window.on_next_frame(move |window, cx| {
                require_foreground(window);
                let before = owner.read(cx).perf_git_probe().expect("Git typing probe");
                let offset = sample % 2;
                assert_eq!((before.document, before.head), (document, pin + offset));
                let stroke = if offset == 0 { "x" } else { "backspace" };
                window.dispatch_keystroke(gpui::Keystroke::parse(stroke).unwrap(), cx);
                let after = owner.read(cx).perf_git_probe().expect("Git typing probe");
                assert_eq!(
                    (after.document, after.version, after.head),
                    (document, before.version + 1, pin + 1 - offset)
                );
            });
        })
        .expect("Git input frame");
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(2),
            |_| measurement::record(|m| m.git_keystrokes() > sample).unwrap_or_default(),
            "a submitted Git marker keystroke",
        )
        .await;
    }
    language_wait(
        view,
        cx,
        Instant::now() + Duration::from_secs(10),
        |view| {
            view.perf_git_probe()
                .is_some_and(|probe| probe.fresh && probe.count >= 1000)
        },
        "the final background marker recompute",
    )
    .await;
    use tempest_ui::state::git_view::DiffMode;
    cx.update(|_, cx| {
        measurement::collect(cx);
        view.read(cx)
            .finish_perf_git_typing()
            .unwrap_or_else(|error| fail(error));
        view.update(cx, |view, cx| view.begin_perf_git_diff(cx))
            .expect("Git diff fixture");
    })
    .expect("Git diff window");
    for mode in [DiffMode::SideBySide, DiffMode::Unified] {
        if mode == DiffMode::Unified {
            cx.update(|_, cx| view.update(cx, |view, cx| view.toggle_perf_git_diff(cx)))
                .expect("Git diff layout toggle");
        }
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(10),
            |view| view.perf_git_diff_ready(mode),
            "a diff with 1000 hunks and 50000 rows",
        )
        .await;
        cx.update(|window, _| scroll_git_diff(window, view.clone(), mode, 0))
            .expect("Git diff scroll window");
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(20),
            |_| measurement::record(|m| m.git_diff_scroll_samples(mode) >= 300).unwrap_or(false),
            "300 submitted Git diff scroll frames",
        )
        .await;
    }
    cx.update(|window, cx| {
        view.update(cx, |view, cx| view.open_perf_merge_view(cx))
            .expect("Git merge fixture");
        scroll_git_merge(window, view.clone(), 0);
    })
    .expect("Git merge scroll window");
    language_wait(
        view,
        cx,
        Instant::now() + Duration::from_secs(20),
        |_| measurement::record(|m| m.git_merge_scroll_samples() >= 300).unwrap_or(false),
        "300 submitted Git merge scroll frames",
    )
    .await;
    cx.update(|_, cx| {
        measurement::collect(cx);
        if let Err(error) = view.read(cx).finish_perf_git() {
            eprintln!("tempest-perf-failed: perf-git {error}");
            std::process::exit(1);
        }
        cx.quit();
    })
    .expect("Git perf shutdown");
}

fn scroll_git_merge(window: &mut Window, view: Entity<Foundation>, step: usize) {
    window.on_next_frame(move |window, cx| {
        require_foreground(window);
        measurement::collect(cx);
        if measurement::record(|m| m.git_merge_scroll_samples() >= 300).unwrap_or(false) {
            return;
        }
        view.update(cx, |view, cx| view.scroll_perf_git_merge(step, cx));
        scroll_git_merge(window, view, (step + 1) % 380);
        window.refresh();
    });
}

fn scroll_git_diff(
    window: &mut Window,
    view: Entity<Foundation>,
    mode: tempest_ui::state::git_view::DiffMode,
    step: usize,
) {
    window.on_next_frame(move |window, cx| {
        require_foreground(window);
        measurement::collect(cx);
        if measurement::record(|m| m.git_diff_scroll_samples(mode) >= 300).unwrap_or(false) {
            return;
        }
        view.update(cx, |view, cx| view.scroll_perf_git_diff(step, cx));
        scroll_git_diff(window, view, mode, (step + 1) % 600);
        window.refresh();
    });
}

async fn prepare_find_tree(
    view: &Entity<Foundation>,
    cx: &mut gpui::AsyncWindowContext,
    open: Box<dyn gpui::Action>,
) {
    cx.update(|window, cx| {
        require_foreground(window);
        window.dispatch_action(open, cx);
    })
    .expect("Find dock window");
    let type_key = |window: &mut Window, cx: &mut App, key: &'static str| {
        window.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
    };
    language_wait(
        view,
        cx,
        Instant::now() + Duration::from_secs(2),
        |view| view.perf_find_tree_field_ready(),
        "the laid-out Find query field",
    )
    .await;
    cx.update(|window, cx| {
        require_foreground(window);
        view.update(cx, |view, cx| view.prepare_perf_find_tree(cx))
            .expect("empty Find tree with a conformance test mask");
        for key in ["f", "u", "n", "c", "t", "i", "o"] {
            type_key(window, cx, key);
        }
        view.read(cx)
            .begin_perf_find_tree()
            .expect("Find dock query");
        type_key(window, cx, "n");
    })
    .expect("Find tree final query key");
    language_wait(
        view,
        cx,
        Instant::now() + Duration::from_secs(15),
        |view| view.perf_find_tree_ready(),
        "a submitted Find tree with at least 5000 matches in 300 files",
    )
    .await;
}

async fn run_find_tree(view: &Entity<Foundation>, cx: &mut gpui::AsyncWindowContext) {
    use tempest_ui::state::measurement::FindTreeOperation::{Collapse, Expand, PageDown};

    prepare_find_tree(view, cx, Box::new(tempest_ui::actions::FindInFiles)).await;
    cx.update(|window, cx| {
        require_foreground(window);
        window.dispatch_keystroke(gpui::Keystroke::parse("down").unwrap(), cx);
    })
    .expect("Find tree focus");
    let operations = [(Collapse, "cmd--"), (Expand, "cmd-=")]
        .into_iter()
        .chain(std::iter::repeat_n((PageDown, "pagedown"), 50))
        .chain([(Collapse, "cmd--"), (Expand, "cmd-=")]);
    for (op, stroke) in operations {
        // Await a new sample because the on-next-frame callback is itself asynchronous.
        let before = measurement::record(|m| {
            let search = m.search.as_ref().unwrap();
            search.scroll_ms.len() + search.expand_all_ms.len() + search.collapse_all_ms.len()
        })
        .unwrap();
        let owner = view.clone();
        cx.update(|window, _| {
            window.on_next_frame(move |window, cx| {
                require_foreground(window);
                assert!(owner.read(cx).start_perf_find_tree_operation(op));
                window.dispatch_keystroke(gpui::Keystroke::parse(stroke).unwrap(), cx);
            });
            window.refresh();
        })
        .expect("Find tree operation frame");
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(2),
            |_| {
                measurement::record(|m| {
                    m.search.as_ref().is_some_and(|search| {
                        search.operation_done()
                            && search.scroll_ms.len()
                                + search.expand_all_ms.len()
                                + search.collapse_all_ms.len()
                                > before
                    })
                })
                .unwrap_or(false)
            },
            "a submitted Find tree operation",
        )
        .await;
    }
    cx.update(|_, cx| {
        measurement::collect(cx);
        view.read(cx)
            .finish_perf_find_tree()
            .unwrap_or_else(|error| fail(error));
        cx.quit();
    })
    .expect("Find tree shutdown");
}

async fn run_replace_preview(view: &Entity<Foundation>, cx: &mut gpui::AsyncWindowContext) {
    prepare_find_tree(view, cx, Box::new(tempest_ui::actions::ReplaceInFiles)).await;
    let key = |window: &mut Window, cx: &mut App, key: &'static str| {
        window.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
    };
    cx.update(|window, cx| {
        require_foreground(window);
        key(window, cx, "tab");
    })
    .expect("replacement field focus");
    language_wait(
        view,
        cx,
        Instant::now() + Duration::from_secs(2),
        |view| view.perf_find_tree_field_ready() && view.perf_replace_preview_epoch().is_some(),
        "the laid-out replacement field",
    )
    .await;

    for cycle in 0..4 {
        for (index, stroke) in ["a", "l", "p", "h", "a"].into_iter().enumerate() {
            let owner = view.clone();
            cx.update(|window, _| {
                window.on_next_frame(move |window, cx| {
                    require_foreground(window);
                    assert!(owner.read(cx).start_perf_replace_preview_keystroke());
                    key(window, cx, stroke);
                });
                window.refresh();
            })
            .expect("replacement preview input frame");
            let samples = cycle * 5 + index + 1;
            language_wait(
                view,
                cx,
                Instant::now() + Duration::from_secs(15),
                |_| {
                    measurement::record(|m| {
                        m.search.as_ref().unwrap().replace_preview_ms.len() == samples
                    })
                    .unwrap_or(false)
                },
                "a submitted replacement preview frame",
            )
            .await;
        }
        let before = cx
            .update(|window, cx| {
                require_foreground(window);
                let before = view.read(cx).perf_replace_preview_epoch().unwrap();
                key(window, cx, "cmd-a");
                key(window, cx, "backspace");
                before
            })
            .expect("clear replacement field");
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(15),
            |view| {
                view.perf_replace_preview_epoch()
                    .is_some_and(|epoch| epoch > before)
            },
            "the refreshed deletion preview",
        )
        .await;
    }
    cx.update(|_, cx| {
        measurement::collect(cx);
        view.read(cx)
            .finish_perf_replace_preview()
            .unwrap_or_else(|error| fail(error));
        cx.quit();
    })
    .expect("replacement preview shutdown");
}

async fn run_usages(view: &Entity<Foundation>, cx: &mut gpui::AsyncWindowContext) {
    let root = std::path::PathBuf::from(std::env::args_os().nth(1).expect("perf fixture root"));
    let text = std::fs::read_to_string(root.join("src/compiler/checker.ts"))
        .expect("pinned TypeScript checker")
        .replace("\r\n", "\n");
    let byte = text
        .find("function getTypeOfSymbol(symbol: Symbol)")
        .expect("pinned Find Usages symbol")
        + "function ".len();

    language_wait(
        view,
        cx,
        Instant::now() + Duration::from_secs(60),
        Foundation::language_server_settled,
        "TypeScript server readiness for Find Usages",
    )
    .await;
    cx.update(|window, cx| {
        require_foreground(window);
        view.update(cx, |view, cx| {
            view.focus_editor(window, cx);
            view.select_at(byte, false, false, cx);
            assert!(matches!(
                view.arrange_language_hover(measurement::HoverProbe::Server, window, cx),
                measurement::HoverArrangement::Ready
            ));
        });
    })
    .expect("warm TypeScript with one hover request");
    let warm = wait_for_language(
        view,
        cx,
        (Instant::now() + Duration::from_secs(12)).into(),
        |_| measurement::record(|m| m.hover_show_ms.is_some()).unwrap_or(false),
        "the warm-up hover answer",
    )
    .await
    .is_ok();

    cx.update(|window, cx| {
        require_foreground(window);
        view.read(cx)
            .begin_perf_usages()
            .expect("Find Usages measurement");
        if warm {
            window.dispatch_keystroke(gpui::Keystroke::parse("escape").unwrap(), cx);
            if !window.is_action_available(&tempest_ui::actions::FindUsages, cx) {
                fail("the Find Usages action");
            }
            window.dispatch_keystroke(gpui::Keystroke::parse("alt-f7").unwrap(), cx);
        } else {
            measurement::record(|m| {
                m.search.as_mut().unwrap().usages_timeout = Some("warm-up hover timed out");
            });
            measurement::collect(cx);
            cx.quit();
        }
    })
    .expect("Find Usages input");
    if !warm {
        return;
    }
    language_wait(
        view,
        cx,
        Instant::now() + Duration::from_secs(15),
        Foundation::perf_usages_finished,
        "a submitted Find Usages tree",
    )
    .await;
    cx.update(|_, cx| {
        view.read(cx)
            .finish_perf_usages()
            .unwrap_or_else(|error| fail(&error));
        measurement::collect(cx);
        cx.quit();
    })
    .expect("Find Usages shutdown");
}

async fn run_search_everywhere(view: &Entity<Foundation>, cx: &mut gpui::AsyncWindowContext) {
    use tempest_ui::{actions::SearchEverywhere, state::search_everywhere::Tab};
    const STROKES: [&str; 6] = ["c", "h", "e", "c", "k", "e"];
    let key = |window: &mut Window, cx: &mut App, stroke: &'static str| {
        window.dispatch_keystroke(gpui::Keystroke::parse(stroke).unwrap(), cx);
    };
    cx.update(|window, cx| {
        require_foreground(window);
        view.read(cx)
            .begin_perf_search_everywhere()
            .expect("Search Everywhere measurement");
        window.dispatch_action(Box::new(SearchEverywhere), cx);
    })
    .expect("Search Everywhere window");
    language_wait(
        view,
        cx,
        Instant::now() + Duration::from_secs(2),
        |_| {
            measurement::record(|m| m.search.as_ref().unwrap().everywhere_open_ms.is_some())
                .unwrap_or(false)
        },
        "the submitted Search Everywhere popup",
    )
    .await;

    for round in 0..3 {
        for (tab, switch) in [(Tab::Files, "tab"), (Tab::All, "shift-tab")] {
            cx.update(|window, cx| {
                require_foreground(window);
                for stroke in ["cmd-a", "backspace", switch, switch] {
                    key(window, cx, stroke);
                }
            })
            .expect("clear Search Everywhere and switch tabs");
            language_wait(
                view,
                cx,
                Instant::now() + Duration::from_secs(15),
                |view| view.perf_search_everywhere_empty(tab),
                "an empty query in the selected Search Everywhere tab",
            )
            .await;
            for (index, stroke) in STROKES.into_iter().enumerate() {
                let owner = view.clone();
                cx.update(|window, _| {
                    window.on_next_frame(move |window, cx| {
                        require_foreground(window);
                        assert!(owner.read(cx).start_perf_search_everywhere_key(tab));
                        key(window, cx, stroke);
                    });
                    window.refresh();
                })
                .expect("Search Everywhere input frame");
                let expected = round * STROKES.len() + index + 1;
                language_wait(
                    view,
                    cx,
                    Instant::now() + Duration::from_secs(15),
                    |_| {
                        measurement::record(|m| {
                            let search = m.search.as_ref().unwrap();
                            let samples = if tab == Tab::All {
                                &search.everywhere_all_results_ms
                            } else {
                                &search.everywhere_files_results_ms
                            };
                            samples.len() == expected
                        })
                        .unwrap_or(false)
                    },
                    "the submitted Search Everywhere results for the keystroke",
                )
                .await;
            }
        }
    }
    cx.update(|_, cx| {
        measurement::collect(cx);
        view.read(cx)
            .finish_perf_search_everywhere()
            .unwrap_or_else(|error| fail(error));
        cx.quit();
    })
    .expect("Search Everywhere shutdown");
}

type InMemoryWorkload = for<'a> fn(
    &'a Entity<Foundation>,
    &'a mut gpui::AsyncWindowContext,
)
    -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'a>>;

fn in_memory_workload(scene: &str) -> Option<InMemoryWorkload> {
    match scene {
        "perf-debug-vars" => Some(run_debug_vars),
        "perf-test-tree" => Some(run_test_tree),
        "perf-problems-tree" => Some(run_problems_tree),
        "perf-json-validate" => Some(run_json_validate),
        "perf-debug-breakpoints" => Some(run_debug_breakpoints),
        "perf-debug-console" => Some(run_debug_console),
        "perf-debug-attach-picker" => Some(run_debug_attach_picker),
        "perf-structure-nav" => Some(run_structure_nav),
        "perf-inlay" => Some(run_inlay),
        "perf-editor-view" => Some(editor_view::run_editor_view),
        "perf-history" => Some(run_history),
        "perf-edit-assist" => Some(edit_assist::run_edit_assist),
        "perf-power-save" => Some(run_power_save),
        "perf-postfix" => Some(run_postfix),
        "perf-safe-delete" => Some(run_safe_delete),
        "perf-web" => Some(run_web),
        "perf-inline-values" | "perf-coverage" => test_debug::workload(scene),
        "perf-todo-tree" => Some(run_todo_tree),
        "perf-code-vision" => Some(run_code_vision),
        "perf-navigation-dropdown" => Some(run_navigation_dropdown),
        "perf-frameworks" => Some(run_frameworks),
        "perf-python-typing" => Some(run_python_typing),
        "perf-rust" => Some(run_rust),
        "perf-agent-chat" => Some(run_agent_chat),
        _ => None,
    }
}

fn run_debug_vars<'a>(
    view: &'a Entity<Foundation>,
    cx: &'a mut gpui::AsyncWindowContext,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'a>> {
    use tempest_ui::state::measurement::DebugVarsReadings;

    Box::pin(async move {
        cx.update(|window, cx| {
            require_foreground(window);
            view.update(cx, |view, cx| view.begin_perf_debug_vars(window, cx))
                .unwrap_or_else(|| fail("the in-memory Variables fixture"));
        })
        .expect("Variables perf window");
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(5),
            |_| {
                measurement::record(|m| {
                    m.debug_vars.as_ref().unwrap().row_count >= DebugVarsReadings::ROW_COUNT
                })
                .unwrap_or(false)
            },
            "5,000 submitted Variables rows",
        )
        .await;
        cx.update(|window, _| scroll_debug_vars(window, view.clone(), 1))
            .expect("Variables scroll window");
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(15),
            |_| {
                measurement::record(|m| {
                    m.debug_vars.as_ref().unwrap().scroll_ms.len()
                        >= DebugVarsReadings::SCROLL_SAMPLES
                })
                .unwrap_or(false)
            },
            "300 submitted Variables scroll frames",
        )
        .await;
        cx.update(|_, cx| view.update(cx, |view, cx| view.prepare_perf_debug_vars_expansions(cx)))
            .expect("Variables expansion window");
        for index in 0..DebugVarsReadings::EXPAND_SAMPLES {
            let owner = view.clone();
            cx.update(|window, _| {
                window.on_next_frame(move |window, cx| {
                    require_foreground(window);
                    owner.update(cx, |view, cx| view.expand_perf_debug_vars(index, cx));
                });
            })
            .expect("Variables expansion frame");
            language_wait(
                view,
                cx,
                Instant::now() + Duration::from_secs(2),
                |_| {
                    measurement::record(|m| m.debug_vars.as_ref().unwrap().expand_ms.len() > index)
                        .unwrap_or(false)
                },
                "a submitted Variables expansion",
            )
            .await;
        }
        cx.update(|_, cx| {
            view.read(cx)
                .finish_perf_debug_vars()
                .unwrap_or_else(|error| fail(error));
            cx.quit();
        })
        .expect("Variables perf shutdown");
    })
}

fn scroll_debug_vars(window: &mut Window, view: Entity<Foundation>, step: usize) {
    use tempest_ui::state::measurement::DebugVarsReadings;
    window.on_next_frame(move |window, cx| {
        require_foreground(window);
        measurement::collect(cx);
        if measurement::record(|m| {
            m.debug_vars.as_ref().unwrap().scroll_ms.len() >= DebugVarsReadings::SCROLL_SAMPLES
        })
        .unwrap_or(false)
        {
            return;
        }
        view.update(cx, |view, cx| view.scroll_perf_debug_vars(step, cx));
        scroll_debug_vars(window, view, step + 1);
        window.refresh();
    });
}

#[test]
fn the_in_memory_driver_routes_perf_debug_vars_to_its_workload() {
    let scene = tempest_ui::state::scenes::find("perf-debug-vars").unwrap();
    let run = in_memory_workload(scene.name).expect("in-memory Variables driver");
    assert!(std::ptr::fn_addr_eq(
        run,
        run_debug_vars as InMemoryWorkload
    ));
    assert!(in_memory_workload("perf-git").is_none());
}

fn run_test_tree<'a>(
    view: &'a Entity<Foundation>,
    cx: &'a mut gpui::AsyncWindowContext,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'a>> {
    use tempest_ui::state::measurement::TestTreeReadings;

    Box::pin(async move {
        cx.update(|window, cx| {
            require_foreground(window);
            view.update(cx, |view, cx| view.begin_perf_test_tree(window, cx))
                .unwrap_or_else(|| fail("the in-memory test tree fixture"));
        })
        .expect("test tree perf window");
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(5),
            |_| {
                measurement::record(|m| {
                    m.test_tree.as_ref().unwrap().row_count >= TestTreeReadings::ROW_COUNT
                })
                .unwrap_or(false)
            },
            "5,000 tests in 200 files painted in the Tests tree",
        )
        .await;
        cx.update(|window, _| scroll_test_tree(window, view.clone(), 1))
            .expect("test tree scroll window");
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(15),
            |_| {
                measurement::record(|m| {
                    m.test_tree.as_ref().unwrap().scroll_ms.len()
                        >= TestTreeReadings::SCROLL_SAMPLES
                })
                .unwrap_or(false)
            },
            "300 submitted Tests scroll frames",
        )
        .await;
        cx.update(|_, cx| view.update(cx, |view, cx| view.scroll_perf_test_tree(0, cx)))
            .expect("test tree scroll to start");
        for batch in 0..TestTreeReadings::APPLY_SAMPLES {
            let owner = view.clone();
            cx.update(|window, _| {
                window.on_next_frame(move |window, cx| {
                    require_foreground(window);
                    owner.update(cx, |view, cx| view.stream_perf_test_tree(batch, cx));
                });
            })
            .expect("test tree apply frame");
            language_wait(
                view,
                cx,
                Instant::now() + Duration::from_secs(2),
                |_| {
                    measurement::record(|m| m.test_tree.as_ref().unwrap().apply_ms.len() > batch)
                        .unwrap_or(false)
                },
                "a submitted test status batch",
            )
            .await;
        }
        cx.update(|_, cx| {
            view.read(cx)
                .finish_perf_test_tree()
                .unwrap_or_else(|error| fail(error));
            cx.quit();
        })
        .expect("test tree perf shutdown");
    })
}

fn scroll_test_tree(window: &mut Window, view: Entity<Foundation>, step: usize) {
    use tempest_ui::state::measurement::TestTreeReadings;
    window.on_next_frame(move |window, cx| {
        require_foreground(window);
        measurement::collect(cx);
        if measurement::record(|m| {
            m.test_tree.as_ref().unwrap().scroll_ms.len() >= TestTreeReadings::SCROLL_SAMPLES
        })
        .unwrap_or(false)
        {
            return;
        }
        view.update(cx, |view, cx| view.scroll_perf_test_tree(step, cx));
        scroll_test_tree(window, view, step + 1);
        window.refresh();
    });
}

#[test]
fn the_in_memory_driver_routes_perf_test_tree_to_its_workload() {
    let scene = tempest_ui::state::scenes::find("perf-test-tree").unwrap();
    let run = in_memory_workload(scene.name).expect("in-memory Tests driver");
    assert!(std::ptr::fn_addr_eq(run, run_test_tree as InMemoryWorkload));
    assert!(in_memory_workload("perf-tree").is_none());
}

async fn run_refactor(view: &Entity<Foundation>, cx: &mut gpui::AsyncWindowContext) {
    use tempest_ui::state::measurement::RefactorReadings;

    cx.update(|window, cx| {
        require_foreground(window);
        view.update(cx, |view, cx| view.begin_perf_refactor_actions(window, cx))
            .unwrap_or_else(|| fail("the synthetic code actions and editor anchor"));
    })
    .expect("code action perf window");
    wait_for_refactor_sample(
        view,
        cx,
        RefactorSampleKind::OpenActions,
        0,
        "the submitted 5,000-action picker",
    )
    .await;

    let kind = RefactorSampleKind::Filter;
    for sample in 0..RefactorReadings::FILTER_SAMPLES {
        let owner = view.clone();
        let previous = cx
            .update(|window, cx| {
                let previous = owner.read(cx).perf_refactor_sample_count(kind);
                window.on_next_frame(move |window, cx| {
                    require_foreground(window);
                    owner
                        .read(cx)
                        .begin_perf_refactor_filter()
                        .unwrap_or_else(|| fail("the code action filter"));
                    let stroke = if sample % 2 == 0 { "p" } else { "backspace" };
                    window.dispatch_keystroke(gpui::Keystroke::parse(stroke).unwrap(), cx);
                });
                previous
            })
            .expect("code action filter frame");
        wait_for_refactor_sample(view, cx, kind, previous, "submitted filtered action rows").await;
    }
    scroll_refactor_list(view, cx, false, RefactorReadings::ACTIONS).await;

    cx.update(|window, cx| {
        require_foreground(window);
        view.update(cx, |view, cx| view.begin_perf_refactor_preview(cx))
            .unwrap_or_else(|| fail("the synthetic refactor preview"));
    })
    .expect("refactor preview perf window");
    wait_for_refactor_sample(
        view,
        cx,
        RefactorSampleKind::OpenPreview,
        0,
        "the submitted 10,000-edit preview",
    )
    .await;
    scroll_refactor_list(view, cx, true, RefactorReadings::PREVIEW_EDITS).await;

    cx.update(|_, cx| {
        measurement::collect(cx);
        if let Err(error) = view.read(cx).finish_perf_refactor() {
            eprintln!("tempest-perf-failed: perf-refactor {error}");
            std::process::exit(1);
        }
        cx.quit();
    })
    .expect("refactor perf shutdown");
}

async fn scroll_refactor_list(
    view: &Entity<Foundation>,
    cx: &mut gpui::AsyncWindowContext,
    preview: bool,
    rows: usize,
) {
    use tempest_ui::state::measurement::RefactorReadings;

    let stride = rows / (RefactorReadings::SCROLL_SAMPLES + 1);
    let kind = if preview {
        RefactorSampleKind::ScrollPreview
    } else {
        RefactorSampleKind::ScrollActions
    };
    for step in 1..=RefactorReadings::SCROLL_SAMPLES {
        let owner = view.clone();
        let previous = cx
            .update(|window, cx| {
                let previous = owner.read(cx).perf_refactor_sample_count(kind);
                window.on_next_frame(move |window, cx| {
                    require_foreground(window);
                    owner
                        .update(cx, |view, cx| {
                            view.scroll_perf_refactor(preview, step * stride, cx)
                        })
                        .unwrap_or_else(|| fail("the refactor scroll list"));
                });
                previous
            })
            .expect("refactor scroll frame");
        wait_for_refactor_sample(
            view,
            cx,
            kind,
            previous,
            "the next submitted refactor scroll position",
        )
        .await;
    }
}

async fn wait_for_refactor_sample(
    view: &Entity<Foundation>,
    cx: &mut gpui::AsyncWindowContext,
    kind: RefactorSampleKind,
    previous: usize,
    waiting: &str,
) {
    language_wait(
        view,
        cx,
        Instant::now() + Duration::from_secs(5),
        |view| view.perf_refactor_sample_completed(kind, previous),
        waiting,
    )
    .await;
}

fn run_problems_tree<'a>(
    view: &'a Entity<Foundation>,
    cx: &'a mut gpui::AsyncWindowContext,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'a>> {
    Box::pin(async move {
        cx.update(|window, cx| {
            require_foreground(window);
            view.update(cx, |view, cx| view.begin_perf_problems_tree(window, cx))
                .unwrap_or_else(|| fail("the in-memory Problems fixture"));
        })
        .expect("Problems perf window");
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(5),
            |_| {
                measurement::record(|m| m.problems_tree.as_ref().unwrap().full_tree_submitted())
                    .unwrap_or(false)
            },
            "a submitted Problems tree with 10,000 diagnostics in 200 expanded files",
        )
        .await;
        cx.update(|window, _| page_problems_tree(window, view.clone()))
            .expect("Problems paging window");
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(15),
            |_| problems_paging_complete(),
            "300 submitted Problems paging frames",
        )
        .await;
        let owner = view.clone();
        cx.update(|window, cx| {
            view.update(cx, |view, cx| view.scroll_perf_problems_tree(false, cx));
            window.on_next_frame(move |window, _| {
                require_foreground(window);
                window.on_next_frame(move |window, cx| {
                    require_foreground(window);
                    owner
                        .update(cx, |view, cx| view.update_perf_problems_tree(cx))
                        .unwrap_or_else(|| fail("the Problems replacement batch"));
                });
            });
            window.refresh();
        })
        .expect("Problems update frame");
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(2),
            |_| {
                measurement::record(|m| m.problems_tree.as_ref().unwrap().update_ms.is_some())
                    .unwrap_or(false)
            },
            "the submitted Problems replacement batch",
        )
        .await;
        cx.update(|_, cx| {
            view.read(cx)
                .finish_perf_problems_tree()
                .unwrap_or_else(|error| fail(error));
            cx.quit();
        })
        .expect("Problems perf shutdown");
    })
}

fn problems_paging_complete() -> bool {
    use tempest_ui::state::measurement::ProblemsTreeReadings;

    measurement::record(|m| {
        m.problems_tree.as_ref().unwrap().scroll_ms.len() >= ProblemsTreeReadings::SCROLL_SAMPLES
    })
    .unwrap_or(false)
}

fn page_problems_tree(window: &mut Window, view: Entity<Foundation>) {
    window.on_next_frame(move |window, cx| {
        require_foreground(window);
        measurement::collect(cx);
        if !problems_paging_complete() {
            view.update(cx, |view, cx| view.scroll_perf_problems_tree(true, cx));
            page_problems_tree(window, view);
            window.refresh();
        }
    });
}

#[test]
fn the_in_memory_driver_routes_perf_problems_tree_to_its_workload() {
    let run = in_memory_workload("perf-problems-tree").expect("in-memory Problems driver");
    assert!(std::ptr::fn_addr_eq(
        run,
        run_problems_tree as InMemoryWorkload
    ));
}

fn run_todo_tree<'a>(
    view: &'a Entity<Foundation>,
    cx: &'a mut gpui::AsyncWindowContext,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'a>> {
    Box::pin(async move {
        let root = std::path::PathBuf::from(std::env::args_os().nth(1).expect("TODO fixture root"));
        cx.background_executor()
            .spawn(async move { prepare_todo_tree_fixture(&root) })
            .await
            .unwrap_or_else(|error| fail(&format!("TODO fixture: {error}")));
        cx.update(|window, cx| {
            require_foreground(window);
            view.update(cx, |view, cx| view.begin_perf_todo_tree(window, cx))
                .unwrap_or_else(|error| fail(&error));
        })
        .expect("TODO perf window");
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(10),
            |_| {
                measurement::record(|m| m.todo_tree.as_ref().unwrap().open_to_frame_ms.is_some())
                    .unwrap_or(false)
            },
            "a submitted TODO tree with 20,000 hits in 2,000 expanded files",
        )
        .await;
        cx.update(|window, _| {
            page_todo_tree(window, view.clone());
            window.refresh();
        })
        .expect("TODO paging window");
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(15),
            |_| todo_paging_complete(),
            "300 submitted TODO paging frames",
        )
        .await;
        cx.update(|_, cx| {
            view.read(cx)
                .finish_perf_todo_tree()
                .unwrap_or_else(|error| fail(&error));
            cx.quit();
        })
        .expect("TODO perf shutdown");
    })
}

fn prepare_todo_tree_fixture(root: &std::path::Path) -> std::io::Result<()> {
    use tempest_ui::state::measurement::TodoTreeReadings;

    let stress = root.join("todo-stress");
    std::fs::create_dir(&stress)?;
    let source: String = (1..=TodoTreeReadings::HITS_PER_FILE)
        .map(|line| format!("// TODO: investigate item {line}\n"))
        .collect();
    for index in 0..TodoTreeReadings::FILE_COUNT {
        std::fs::write(stress.join(format!("file-{index:04}.ts")), &source)?;
    }
    Ok(())
}

fn todo_paging_complete() -> bool {
    use tempest_ui::state::measurement::TodoTreeReadings;

    measurement::record(|m| {
        m.todo_tree.as_ref().unwrap().scroll_frames >= TodoTreeReadings::SCROLL_SAMPLES
    })
    .unwrap_or(false)
}

fn page_todo_tree(window: &mut Window, view: Entity<Foundation>) {
    window.on_next_frame(move |window, cx| {
        require_foreground(window);
        measurement::collect(cx);
        if !todo_paging_complete() {
            view.update(cx, |view, cx| view.scroll_perf_todo_tree(cx));
            page_todo_tree(window, view);
            window.refresh();
        }
    });
}

#[test]
fn perf_todo_tree_routes_to_the_workload_and_generates_20_000_comments() {
    let run = in_memory_workload("perf-todo-tree").expect("TODO driver");
    assert!(std::ptr::fn_addr_eq(run, run_todo_tree as InMemoryWorkload));
    let root = tempfile::tempdir().unwrap();
    prepare_todo_tree_fixture(root.path()).unwrap();
    let files: Vec<_> = root
        .path()
        .join("todo-stress")
        .read_dir()
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(files.len(), 2_000);
    for file in files {
        let contents = std::fs::read_to_string(file).unwrap();
        assert_eq!(contents.lines().count(), 10);
        assert!(contents.lines().all(|line| line.starts_with("// TODO: ")));
    }
    assert_eq!(
        prepare_todo_tree_fixture(root.path()).unwrap_err().kind(),
        std::io::ErrorKind::AlreadyExists
    );
}

fn run_json_validate<'a>(
    view: &'a Entity<Foundation>,
    cx: &'a mut gpui::AsyncWindowContext,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'a>> {
    use tempest_ui::state::measurement::JsonValidateReadings;

    Box::pin(async move {
        let (_fixture, paths) = cx
            .background_executor()
            .spawn(async { crate::json_fixture::perf() })
            .await
            .unwrap_or_else(|error| fail(&format!("JSON performance fixture: {error}")));
        for (large, path) in [(false, &paths[0]), (true, &paths[1])] {
            cx.update(|window, cx| {
                require_foreground(window);
                view.update(cx, |view, cx| {
                    view.open_document(path.clone(), cx);
                    view.focus_editor(window, cx);
                });
            })
            .expect("JSON validation window");
            language_wait(
                view,
                cx,
                Instant::now() + Duration::from_secs(15),
                |view| view.perf_json_validation_ready(path),
                "initial JSON diagnostics",
            )
            .await;
            cx.update(|_, cx| {
                view.read(cx)
                    .begin_perf_json_validate(large)
                    .unwrap_or_else(|error| fail(error));
            })
            .expect("JSON validation measurement");
            for sample in 1..=JsonValidateReadings::EDITS {
                cx.update(|window, cx| {
                    require_foreground(window);
                    view.update(cx, |view, cx| {
                        view.edit_perf_json_validate(large, window, cx)
                            .unwrap_or_else(|error| fail(error));
                    });
                })
                .expect("JSON validation edit");
                language_wait(
                    view,
                    cx,
                    Instant::now() + Duration::from_secs(15),
                    |_| {
                        measurement::record(|m| {
                            m.json_validate.as_ref().unwrap().samples(large).len() == sample
                        })
                        .unwrap_or(false)
                    },
                    "JSON diagnostics after an edit",
                )
                .await;
            }
        }
        cx.update(|_, cx| {
            view.read(cx)
                .finish_perf_json_validate()
                .unwrap_or_else(|error| fail(error));
            measurement::collect(cx);
            cx.quit();
        })
        .expect("JSON validation shutdown");
    })
}

#[test]
fn the_in_memory_driver_routes_perf_json_validate_to_its_workload() {
    let scene = tempest_ui::state::scenes::find("perf-json-validate").unwrap();
    let run = in_memory_workload(scene.name).expect("JSON validation driver");
    assert!(std::ptr::fn_addr_eq(
        run,
        run_json_validate as InMemoryWorkload
    ));
}

fn run_debug_breakpoints<'a>(
    view: &'a Entity<Foundation>,
    cx: &'a mut gpui::AsyncWindowContext,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'a>> {
    use tempest_ui::state::measurement::DebugBreakpointsReadings as Readings;

    Box::pin(async move {
        cx.update(|window, cx| {
            require_foreground(window);
            view.update(cx, |view, cx| view.begin_perf_debug_breakpoints(window, cx))
                .unwrap_or_else(|| fail("the in-memory Breakpoints fixture"));
        })
        .expect("Breakpoints perf window");
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(5),
            |_| debug_breakpoints_measured(Readings::fixture_rendered),
            "5,000 submitted breakpoints in 200 files",
        )
        .await;
        cx.update(|window, _| scroll_debug_breakpoints(window, view.clone(), 1))
            .expect("Breakpoints scroll window");
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(15),
            |_| debug_breakpoints_measured(|m| m.scroll_ms.len() >= Readings::SCROLL_SAMPLES),
            "300 submitted Breakpoints scroll frames",
        )
        .await;
        for index in 0..Readings::TOGGLE_SAMPLES {
            let owner = view.clone();
            cx.update(|window, _| {
                window.on_next_frame(move |window, cx| {
                    require_foreground(window);
                    owner.update(cx, |view, cx| view.toggle_perf_debug_breakpoints(cx));
                });
            })
            .expect("Breakpoints group toggle frame");
            language_wait(
                view,
                cx,
                Instant::now() + Duration::from_secs(2),
                |_| debug_breakpoints_measured(|m| m.toggle_ms.len() > index),
                "a submitted Exception Breakpoints group toggle",
            )
            .await;
        }
        cx.update(|_, cx| {
            view.read(cx)
                .finish_perf_debug_breakpoints()
                .unwrap_or_else(|error| fail(error));
            cx.quit();
        })
        .expect("Breakpoints perf shutdown");
    })
}

fn run_debug_console<'a>(
    view: &'a Entity<Foundation>,
    cx: &'a mut gpui::AsyncWindowContext,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'a>> {
    use tempest_ui::state::measurement::DebugConsoleReadings as Readings;

    Box::pin(async move {
        cx.update(|window, cx| {
            require_foreground(window);
            view.update(cx, |view, cx| view.begin_perf_debug_console(window, cx))
                .unwrap_or_else(|| fail("the in-memory Console fixture"));
        })
        .expect("Console perf window");
        let deadline = Instant::now() + Duration::from_secs(15);
        for batch in 0..Readings::STREAM_BATCHES {
            debug_perf_frame(
                view,
                cx,
                deadline,
                move |view, _, cx| view.stream_perf_debug_console(batch, cx),
                || {
                    measurement::record(|m| {
                        m.debug_console.as_ref().unwrap().stream_ms.len() > batch
                    })
                    .unwrap_or(false)
                },
                "a submitted Console output batch",
            )
            .await;
        }
        let deadline = Instant::now() + Duration::from_secs(15);
        for step in 0..Readings::SCROLL_SAMPLES {
            debug_perf_frame(
                view,
                cx,
                deadline,
                move |view, _, cx| view.scroll_perf_debug_console(step % 2 == 1, cx),
                || {
                    measurement::record(|m| {
                        m.debug_console.as_ref().unwrap().scroll_ms.len() > step
                    })
                    .unwrap_or(false)
                },
                "a submitted Console scroll frame",
            )
            .await;
        }
        cx.update(|_, cx| {
            view.read(cx)
                .finish_perf_debug_console()
                .unwrap_or_else(|error| fail(error));
            cx.quit();
        })
        .expect("Console perf shutdown");
    })
}

fn run_agent_chat<'a>(
    view: &'a Entity<Foundation>,
    cx: &'a mut gpui::AsyncWindowContext,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'a>> {
    use tempest_ui::state::measurement::AgentChatReadings;

    Box::pin(async move {
        let deltas = measurement::perf_agent_chat_deltas();
        cx.update(|window, cx| {
            require_foreground(window);
            view.update(cx, |view, cx| view.begin_perf_agent_chat(window, cx))
                .unwrap_or_else(|| fail("the in-memory Agent Chat fixture"));
        })
        .expect("Agent Chat perf window");
        let deadline = Instant::now() + Duration::from_secs(180);
        for (batch, delta) in deltas.into_iter().enumerate() {
            debug_perf_frame(
                view,
                cx,
                deadline,
                move |view, window, cx| view.stream_perf_agent_chat(delta, window, cx),
                || {
                    measurement::record(|m| m.agent_chat.as_ref().unwrap().stream_ms.len() > batch)
                        .unwrap_or(false)
                },
                "a submitted Agent Chat output batch",
            )
            .await;
        }
        let deadline = Instant::now() + Duration::from_secs(30);
        for step in 0..AgentChatReadings::SCROLL_SAMPLES {
            debug_perf_frame(
                view,
                cx,
                deadline,
                move |view, _, cx| view.scroll_perf_agent_chat(step % 2 == 1, cx),
                || {
                    measurement::record(|m| m.agent_chat.as_ref().unwrap().scroll_ms.len() > step)
                        .unwrap_or(false)
                },
                "a submitted Agent Chat scroll frame",
            )
            .await;
        }
        cx.update(|_, cx| {
            view.read(cx)
                .finish_perf_agent_chat()
                .unwrap_or_else(|error| fail(error));
            cx.quit();
        })
        .expect("Agent Chat perf shutdown");
    })
}

fn run_debug_attach_picker<'a>(
    view: &'a Entity<Foundation>,
    cx: &'a mut gpui::AsyncWindowContext,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'a>> {
    use tempest_ui::state::measurement::DebugAttachPickerReadings as Readings;

    Box::pin(async move {
        let deadline = Instant::now() + Duration::from_secs(10);
        debug_perf_frame(
            view,
            cx,
            deadline,
            |view, window, cx| {
                view.begin_perf_debug_attach_picker(window, cx)
                    .unwrap_or_else(|| fail("the in-memory attach picker fixture"));
            },
            || debug_attach_picker_measured(|m| m.open_ms.is_some()),
            "the first submitted attach picker frame",
        )
        .await;
        for pass in 0..Readings::FILTER_PASSES {
            for typed in 1..=Readings::FILTER.len() {
                let samples = pass * Readings::FILTER.len() + typed;
                debug_perf_frame(
                    view,
                    cx,
                    deadline,
                    move |view, window, cx| view.type_perf_debug_attach_picker(typed, window, cx),
                    || debug_attach_picker_measured(|m| m.filter_ms.len() == samples),
                    "a submitted attach picker filter frame",
                )
                .await;
            }
            debug_perf_frame(
                view,
                cx,
                deadline,
                Foundation::clear_perf_debug_attach_picker,
                || debug_attach_picker_measured(Readings::filter_cleared),
                "a submitted unfiltered attach picker frame",
            )
            .await;
        }
        cx.update(|_, cx| {
            view.read(cx)
                .finish_perf_debug_attach_picker()
                .unwrap_or_else(|error| fail(error));
            cx.quit();
        })
        .expect("attach picker perf shutdown");
    })
}

fn debug_attach_picker_measured(
    check: impl FnOnce(&tempest_ui::state::measurement::DebugAttachPickerReadings) -> bool,
) -> bool {
    measurement::record(|m| m.debug_attach_picker.as_ref().is_some_and(check)).unwrap_or(false)
}

async fn debug_perf_frame(
    view: &Entity<Foundation>,
    cx: &mut gpui::AsyncWindowContext,
    deadline: Instant,
    update: impl FnOnce(&mut Foundation, &mut Window, &mut gpui::Context<Foundation>) + 'static,
    submitted: impl Fn() -> bool,
    waiting: &str,
) {
    let owner = view.clone();
    cx.update(|window, _| {
        window.on_next_frame(move |window, cx| {
            require_foreground(window);
            owner.update(cx, |view, cx| update(view, window, cx));
        });
    })
    .expect("debug performance frame");
    language_wait(view, cx, deadline, |_| submitted(), waiting).await;
}

fn debug_breakpoints_measured(
    check: impl FnOnce(&tempest_ui::state::measurement::DebugBreakpointsReadings) -> bool,
) -> bool {
    measurement::record(|m| m.debug_breakpoints.as_ref().is_some_and(check)).unwrap_or(false)
}

fn scroll_debug_breakpoints(window: &mut Window, view: Entity<Foundation>, step: usize) {
    use tempest_ui::state::measurement::DebugBreakpointsReadings;
    window.on_next_frame(move |window, cx| {
        require_foreground(window);
        measurement::collect(cx);
        if debug_breakpoints_measured(|m| {
            m.scroll_ms.len() >= DebugBreakpointsReadings::SCROLL_SAMPLES
        }) {
            return;
        }
        view.update(cx, |view, cx| view.scroll_perf_debug_breakpoints(step, cx));
        scroll_debug_breakpoints(window, view, step + 1);
        window.refresh();
    });
}

#[test]
fn the_in_memory_driver_routes_perf_debug_breakpoints_to_its_workload() {
    let scene = tempest_ui::state::scenes::find("perf-debug-breakpoints").unwrap();
    let run = in_memory_workload(scene.name).expect("in-memory Breakpoints driver");
    assert!(std::ptr::fn_addr_eq(
        run,
        run_debug_breakpoints as InMemoryWorkload
    ));
}

#[test]
fn the_in_memory_driver_routes_perf_debug_console_to_its_workload() {
    let scene = tempest_ui::state::scenes::find("perf-debug-console").unwrap();
    let run = in_memory_workload(scene.name).expect("in-memory Console driver");
    assert!(std::ptr::fn_addr_eq(
        run,
        run_debug_console as InMemoryWorkload
    ));
}

#[test]
fn the_in_memory_driver_routes_perf_agent_chat_to_its_workload() {
    let scene = tempest_ui::state::scenes::find("perf-agent-chat").unwrap();
    let run = in_memory_workload(scene.name).expect("in-memory Agent Chat driver");
    assert!(std::ptr::fn_addr_eq(
        run,
        run_agent_chat as InMemoryWorkload
    ));
    use tempest_ui::state::{markdown::INPUT_LIMIT, measurement::AgentChatReadings as Readings};
    let deltas = measurement::perf_agent_chat_deltas();
    let growth = Readings::STREAM_BATCHES - Readings::FENCE_GROWTH_BATCHES;
    assert!(
        deltas[..growth]
            .iter()
            .all(|delta| (1..=40).contains(&delta.len()))
    );
    assert!(
        deltas[growth..]
            .iter()
            .all(|delta| (1..=5).contains(&delta.len()))
    );
    let reply = deltas.concat();
    let tail = reply[reply.rfind("```rust\n").unwrap()..].len();
    assert!((15_000..INPUT_LIMIT).contains(&tail));
}

#[test]
fn the_in_memory_driver_routes_perf_debug_attach_picker_to_its_workload() {
    let scene = tempest_ui::state::scenes::find("perf-debug-attach-picker").unwrap();
    let run = in_memory_workload(scene.name).expect("in-memory attach picker driver");
    assert!(std::ptr::fn_addr_eq(
        run,
        run_debug_attach_picker as InMemoryWorkload
    ));
}

#[test]
fn the_in_memory_driver_routes_perf_structure_nav_to_its_workload() {
    let scene = tempest_ui::state::scenes::find("perf-structure-nav").unwrap();
    assert_eq!(scene.steps, &[tempest_ui::state::scenes::Step::ShowShell]);
    assert!(!scene.tree_required);
    let run = in_memory_workload(scene.name).expect("in-memory Structure navigation driver");
    assert!(std::ptr::fn_addr_eq(
        run,
        run_structure_nav as InMemoryWorkload
    ));
}

#[test]
fn structure_nav_lsp_guard_detects_sent_symbol_requests_for_its_workload_uri() {
    use measurement::structure_nav_requested_symbols;
    let uri = "file:///fixture%20root/workload.ts";
    let received = r#"{"direction":"Received","message":{"method":"textDocument/documentSymbol","params":{"textDocument":{"uri":"file:///fixture%20root/workload.ts"}}}}"#;
    let other = received
        .replace("Received", "Sent")
        .replace("workload.ts", "other.ts");
    let did_open = received
        .replace("Received", "Sent")
        .replace("documentSymbol", "didOpen");
    let safe = format!("{received}\n{other}\n{did_open}\n");
    assert!(!structure_nav_requested_symbols(safe.as_bytes(), uri).unwrap());
    let sent = received.replace("Received", "Sent");
    assert!(structure_nav_requested_symbols(format!("{safe}{sent}\n").as_bytes(), uri).unwrap());
}

fn run_structure_nav<'a>(
    view: &'a Entity<Foundation>,
    cx: &'a mut gpui::AsyncWindowContext,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'a>> {
    use tempest_ui::state::measurement::StructureNavReadings as Readings;
    Box::pin(async move {
        let root = std::env::args_os().nth(1).expect("perf fixture root");
        let file = tempfile::Builder::new()
            .prefix(".tempest-structure-nav-")
            .suffix(".ts")
            .tempfile_in(root)
            .unwrap_or_else(|error| fail(&format!("the Structure fixture file: {error}")));
        let uri = cx
            .update(|window, cx| {
                require_foreground(window);
                view.update(cx, |view, cx| {
                    view.begin_perf_structure_nav(file.path(), window, cx)
                })
                .unwrap_or_else(|error| fail(error))
            })
            .expect("Structure navigation perf window");
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(10),
            |_| structure_nav_measured(|run| run.editor_rendered),
            "the submitted Structure fixture editor",
        )
        .await;
        structure_nav_keys(view, cx, StructureNavKeys::Typing(false)).await;

        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.prepare_perf_structure_typing(true, window, cx)
            });
        })
        .expect("the editor with Structure and breadcrumbs enabled");
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(5),
            |_| structure_nav_measured(Readings::fixture_rendered),
            "50,000 submitted Structure symbols",
        )
        .await;
        structure_nav_keys(view, cx, StructureNavKeys::Typing(true)).await;

        cx.update(|_, cx| view.update(cx, |view, cx| view.prepare_perf_breadcrumbs(cx)))
            .expect("the breadcrumb caret starting position");
        structure_nav_keys(view, cx, StructureNavKeys::Caret).await;

        cx.update(|window, _| scroll_structure_nav(window, view.clone(), 1))
            .expect("the Structure scroll window");
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(15),
            |_| structure_nav_measured(|run| run.scroll_ms.len() >= Readings::SCROLL_SAMPLES),
            "300 submitted Structure scroll frames",
        )
        .await;

        cx.update(|window, cx| {
            view.update(cx, |view, cx| view.focus_perf_structure_filter(window, cx))
        })
        .expect("the Structure filter focus");
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(2),
            |_| structure_nav_measured(|run| run.filter_rendered),
            "the submitted focused Structure filter",
        )
        .await;
        structure_nav_keys(view, cx, StructureNavKeys::Filter).await;

        cx.update(|window, cx| {
            require_foreground(window);
            view.update(cx, |view, cx| {
                view.prepare_perf_structure_typing(false, window, cx);
                view.begin_perf_call_hierarchy(window, cx)
                    .unwrap_or_else(|error| fail(error));
            });
        })
        .expect("the call hierarchy perf window");
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(5),
            |_| structure_nav_measured(|run| run.call_hierarchy_adopt_ms.is_some()),
            "5,000 submitted caller rows",
        )
        .await;
        cx.update(|window, _| scroll_call_hierarchy(window, view.clone(), 1))
            .expect("the call hierarchy scroll window");
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(15),
            |_| call_hierarchy_scroll_complete(),
            "300 submitted call hierarchy scroll frames",
        )
        .await;

        cx.update(|window, cx| {
            require_foreground(window);
            view.update(cx, |view, cx| {
                view.open_perf_recent_locations(window, cx)
                    .unwrap_or_else(|error| fail(error));
            });
        })
        .expect("the Recent Locations perf window");
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(5),
            |_| structure_nav_measured(|run| run.recent_locations_open_ms.is_some()),
            "50 submitted recent locations with 25 snippets from disk",
        )
        .await;

        if let Some(path) = std::env::var_os("TEMPEST_LSP_LOG") {
            match std::fs::File::open(path) {
                Ok(log) => match measurement::structure_nav_requested_symbols(
                    std::io::BufReader::new(log),
                    &uri,
                ) {
                    Ok(false) => {}
                    Ok(true) => fail(
                        "Structure navigation sampling without a documentSymbol request for the fixture URI",
                    ),
                    Err(error) => {
                        fail(&format!("a readable Structure navigation LSP log: {error}"))
                    }
                },
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => fail(&format!("the Structure navigation LSP log: {error}")),
            }
        }

        cx.update(|_, cx| {
            view.read(cx)
                .finish_perf_structure_nav()
                .unwrap_or_else(|error| fail(error));
            cx.quit();
        })
        .expect("Structure navigation perf shutdown");
    })
}

fn structure_nav_measured(
    check: impl FnOnce(&tempest_ui::state::measurement::StructureNavReadings) -> bool,
) -> bool {
    measurement::record(|m| m.structure_nav.as_ref().is_some_and(check)).unwrap_or(false)
}

#[derive(Clone, Copy)]
enum StructureNavKeys {
    Typing(bool),
    Caret,
    Filter,
}

async fn structure_nav_keys(
    view: &Entity<Foundation>,
    cx: &mut gpui::AsyncWindowContext,
    phase: StructureNavKeys,
) {
    use tempest_ui::state::measurement::StructureNavReadings;
    for index in 0..StructureNavReadings::KEY_SAMPLES {
        let owner = view.clone();
        cx.update(|window, _| {
            window.on_next_frame(move |window, cx| {
                require_foreground(window);
                let view = owner.read(cx);
                let (request, key) = match phase {
                    StructureNavKeys::Typing(enabled) => {
                        (view.type_perf_structure_nav(enabled), "x")
                    }
                    StructureNavKeys::Caret => (view.move_perf_breadcrumbs(), "down"),
                    StructureNavKeys::Filter if index % 2 == 0 => {
                        (view.filter_perf_structure("9"), "9")
                    }
                    StructureNavKeys::Filter => (view.filter_perf_structure(""), "backspace"),
                };
                request.unwrap_or_else(|| fail("Structure navigation input preparation"));
                window.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
            });
        })
        .expect("Structure navigation input window");
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(2),
            |_| {
                structure_nav_measured(|run| {
                    let samples = match phase {
                        StructureNavKeys::Typing(false) => &run.baseline_ms,
                        StructureNavKeys::Typing(true) => &run.typing_ms,
                        StructureNavKeys::Caret => &run.caret_ms,
                        StructureNavKeys::Filter => &run.filter_ms,
                    };
                    samples.len() > index
                })
            },
            match phase {
                StructureNavKeys::Typing(false) => "a submitted baseline editor keystroke",
                StructureNavKeys::Typing(true) => {
                    "a submitted editor keystroke with Structure and breadcrumbs"
                }
                StructureNavKeys::Caret => "a submitted breadcrumb caret step",
                StructureNavKeys::Filter => "a submitted Structure filter result",
            },
        )
        .await;
    }
}

fn scroll_structure_nav(window: &mut Window, view: Entity<Foundation>, step: usize) {
    use tempest_ui::state::measurement::StructureNavReadings;
    window.on_next_frame(move |window, cx| {
        require_foreground(window);
        measurement::collect(cx);
        if structure_nav_measured(|run| run.scroll_ms.len() >= StructureNavReadings::SCROLL_SAMPLES)
        {
            return;
        }
        view.update(cx, |view, cx| view.scroll_perf_structure(step, cx));
        scroll_structure_nav(window, view, step + 1);
        window.refresh();
    });
}

fn call_hierarchy_scroll_complete() -> bool {
    use tempest_ui::state::measurement::StructureNavReadings;
    structure_nav_measured(|run| {
        run.call_hierarchy_scroll_ms.len() >= StructureNavReadings::SCROLL_SAMPLES
    })
}

fn scroll_call_hierarchy(window: &mut Window, view: Entity<Foundation>, step: usize) {
    window.on_next_frame(move |window, cx| {
        require_foreground(window);
        measurement::collect(cx);
        if call_hierarchy_scroll_complete() {
            return;
        }
        view.update(cx, |view, cx| view.scroll_perf_call_hierarchy(step, cx));
        scroll_call_hierarchy(window, view, step + 1);
        window.refresh();
    });
}

#[test]
fn the_in_memory_driver_routes_perf_inlay_to_its_workload() {
    let scene = tempest_ui::state::scenes::find("perf-inlay").unwrap();
    let run = in_memory_workload(scene.name).expect("in-memory inlay hints driver");
    assert!(std::ptr::fn_addr_eq(run, run_inlay as InMemoryWorkload));
}

fn run_inlay<'a>(
    view: &'a Entity<Foundation>,
    cx: &'a mut gpui::AsyncWindowContext,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'a>> {
    use tempest_ui::state::measurement::InlayReadings;

    Box::pin(async move {
        cx.update(|window, cx| {
            require_foreground(window);
            view.update(cx, |view, cx| {
                view.begin_perf_inlay(window, cx)
                    .unwrap_or_else(|error| fail(error));
            });
        })
        .expect("the inlay hints perf window");
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(5),
            |_| inlay_measured(InlayReadings::ready),
            "a submitted editor frame with visible inlay hints",
        )
        .await;

        cx.update(|window, _| scroll_inlay(window, view.clone()))
            .expect("the inlay hints scroll window");
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(15),
            |_| inlay_scroll_complete(),
            "300 submitted inlay scroll frames",
        )
        .await;

        cx.update(|window, cx| {
            require_foreground(window);
            view.update(cx, |view, cx| {
                view.prepare_perf_inlay_typing(window, cx)
                    .unwrap_or_else(|| fail("the inlay hint typing pin"));
            });
        })
        .expect("the inlay hint editor");

        for index in 0..InlayReadings::KEY_SAMPLES {
            let owner = view.clone();
            cx.update(|window, _| {
                window.on_next_frame(move |window, cx| {
                    require_foreground(window);
                    owner
                        .read(cx)
                        .type_perf_inlay()
                        .unwrap_or_else(|| fail("inlay hint input preparation"));
                    let key = if index % 2 == 0 { "9" } else { "backspace" };
                    window.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
                });
                window.refresh();
            })
            .expect("the inlay hint input window");
            language_wait(
                view,
                cx,
                Instant::now() + Duration::from_secs(2),
                |_| inlay_measured(|run| run.keystrokes.len() > index),
                "a submitted inlay hint keystroke",
            )
            .await;
        }

        cx.update(|_, cx| {
            view.read(cx)
                .finish_perf_inlay()
                .unwrap_or_else(|error| fail(error));
            cx.quit();
        })
        .expect("inlay hint perf shutdown");
    })
}

fn inlay_measured(
    check: impl FnOnce(&tempest_ui::state::measurement::InlayReadings) -> bool,
) -> bool {
    measurement::record(|m| m.inlay.as_ref().is_some_and(check)).unwrap_or(false)
}

fn inlay_scroll_complete() -> bool {
    use tempest_ui::state::measurement::InlayReadings;
    inlay_measured(|run| run.scroll.len() >= InlayReadings::SCROLL_SAMPLES)
}

fn scroll_inlay(window: &mut Window, view: Entity<Foundation>) {
    window.on_next_frame(move |window, cx| {
        require_foreground(window);
        measurement::collect(cx);
        if inlay_scroll_complete() {
            return;
        }
        view.update(cx, |view, cx| view.scroll_perf_inlay(cx));
        scroll_inlay(window, view);
    });
    window.refresh();
}

mod editor_view;

#[test]
fn the_in_memory_driver_routes_perf_history_to_its_workload() {
    let scene = tempest_ui::state::scenes::find("perf-history").unwrap();
    let run = in_memory_workload(scene.name).expect("in-memory History driver");
    assert!(std::ptr::fn_addr_eq(run, run_history as InMemoryWorkload));
}

fn run_history<'a>(
    view: &'a Entity<Foundation>,
    cx: &'a mut gpui::AsyncWindowContext,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'a>> {
    use measurement::HistoryPerfFixture;
    use tempest_ui::state::measurement::HistoryReadings as Readings;

    Box::pin(async move {
        cx.update(|window, cx| {
            require_foreground(window);
            view.update(cx, |view, cx| view.begin_perf_history(cx))
                .unwrap_or_else(|| fail("the in-memory History fixture"));
        })
        .expect("History perf window");
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(5),
            |_| history_measured(Readings::fixture_rendered),
            "5,000 submitted History rows",
        )
        .await;
        cx.update(|window, _| scroll_history(window, view.clone(), 1))
            .expect("History scroll window");
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(15),
            |_| history_measured(|history| history.scroll_ms.len() == Readings::SCROLL_SAMPLES),
            "300 submitted History scroll frames",
        )
        .await;

        let scratch = tempfile::tempdir().expect("temporary History perf fixtures");
        let path = scratch.path().to_owned();
        let fixture = cx
            .background_executor()
            .spawn(async move { HistoryPerfFixture::prepare(path) })
            .await
            .unwrap_or_else(|error| fail(&error));
        let external = cx
            .update(|window, cx| {
                require_foreground(window);
                view.read(cx)
                    .measure_perf_history_external(&fixture)
                    .unwrap_or_else(|| fail("the external snapshot handoff"))
            })
            .expect("History external snapshot window");
        external
            .await
            .expect("History worker completion")
            .unwrap_or_else(|error| fail(&error));
        cx.background_executor()
            .spawn(async move {
                let result = fixture.snapshot_vcs();
                drop(scratch);
                result
            })
            .await
            .unwrap_or_else(|error| fail(&error));

        cx.update(|window, cx| {
            require_foreground(window);
            measurement::collect(cx);
            view.read(cx)
                .finish_perf_history()
                .unwrap_or_else(|error| fail(error));
            cx.quit();
        })
        .expect("History perf shutdown");
    })
}

fn history_measured(
    check: impl FnOnce(&tempest_ui::state::measurement::HistoryReadings) -> bool,
) -> bool {
    measurement::record(|m| m.history.as_ref().is_some_and(check)).unwrap_or(false)
}

fn scroll_history(window: &mut Window, view: Entity<Foundation>, step: usize) {
    use tempest_ui::state::measurement::HistoryReadings;

    window.on_next_frame(move |window, cx| {
        require_foreground(window);
        measurement::collect(cx);
        if history_measured(|history| history.scroll_ms.len() == HistoryReadings::SCROLL_SAMPLES) {
            return;
        }
        view.update(cx, |view, cx| view.scroll_perf_history(step, cx))
            .unwrap_or_else(|| fail("the active History list"));
        scroll_history(window, view, step + 1);
        window.refresh();
    });
}

mod edit_assist;

async fn run_large_untracked(
    view: &Entity<Foundation>,
    cx: &mut gpui::AsyncWindowContext,
    deadline: Instant,
) {
    language_wait(
        view,
        cx,
        deadline,
        |view| {
            view.server_trust() == Some(true)
                && view.perf_large_untracked_commit_visible()
                && measurement::record(|m| m.files.iter().any(|file| file.text.is_some()))
                    .unwrap_or(false)
        },
        "trusted untracked fixture with the Commit dock and submitted editor text",
    )
    .await;
    cx.update(|window, cx| view.update(cx, |view, cx| view.focus_editor(window, cx)))
        .expect("untracked fixture editor");
    let mut refresh_requested = None;
    for index in 0..100 {
        cx.update(|window, cx| {
            // Keep one requested refresh outstanding during typing. A warm scan
            // can be too short to provide enough overlapping edits on its own.
            if refresh_requested.is_none_or(large_untracked_scan_completed) {
                let requested_at = measurement::now();
                refresh_requested = view
                    .read(cx)
                    .refresh_perf_large_untracked()
                    .then_some(requested_at);
            }
            schedule_large_untracked_edit(window, index);
        })
        .expect("untracked fixture typing window");
        language_wait(
            view,
            cx,
            deadline,
            |_| {
                measurement::record(|m| {
                    m.large_untracked.as_ref().unwrap().typing_edits.len() > index
                })
                .unwrap_or(false)
            },
            "a submitted untracked-fixture editor edit",
        )
        .await;
    }
    language_wait(
        view,
        cx,
        deadline,
        |view| {
            refresh_requested.is_some_and(large_untracked_scan_completed)
                && view.finish_perf_large_untracked()
        },
        "the background Git refresh and an adopted status with the Commit dock visible",
    )
    .await;
    cx.update(|_, cx| cx.quit())
        .expect("untracked fixture shutdown");
}

fn schedule_large_untracked_edit(window: &mut Window, index: usize) {
    // Include foreground stalls while the keystroke waits for its frame.
    let scheduled_at = measurement::now();
    window.on_next_frame(move |window, cx| {
        require_foreground(window);
        let key = if index % 2 == 0 { "x" } else { "backspace" };
        let key = gpui::Keystroke::parse(key).unwrap();
        measurement::record(|m| {
            m.large_untracked
                .as_mut()
                .unwrap()
                .dispatch_edit(scheduled_at);
        });
        window.dispatch_keystroke(key, cx);
    });
    window.refresh();
}

fn large_untracked_scan_completed(requested_at: f64) -> bool {
    measurement::record(|m| {
        m.work_profiles
            .iter()
            .any(|span| span.scope == "git.status" && span.start >= requested_at)
    })
    .unwrap_or(false)
}

fn run_power_save<'a>(
    view: &'a Entity<Foundation>,
    cx: &'a mut gpui::AsyncWindowContext,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'a>> {
    use tempest_ui::state::measurement::PowerSaveReadings;

    Box::pin(async move {
        cx.update(|window, cx| {
            require_foreground(window);
            view.update(cx, |view, cx| view.begin_perf_power_save(window, cx))
                .unwrap_or_else(|| fail("the in-memory Power Save fixture"));
        })
        .expect("the Power Save perf window");

        for on in [false, true] {
            if on {
                cx.update(|window, cx| {
                    require_foreground(window);
                    view.update(cx, |view, cx| view.start_perf_power_save_on(cx))
                        .unwrap_or_else(|| fail("100 submitted keystrokes with Power Save off"));
                })
                .expect("the Power Save transition window");
            }
            language_wait(
                view,
                cx,
                Instant::now() + Duration::from_secs(5),
                |view| view.perf_power_save_ready(on),
                "the submitted Power Save phase fixture",
            )
            .await;

            for index in 0..PowerSaveReadings::KEY_SAMPLES {
                let owner = view.clone();
                cx.update(|window, _| {
                    window.on_next_frame(move |window, cx| {
                        require_foreground(window);
                        owner
                            .read(cx)
                            .type_perf_power_save()
                            .unwrap_or_else(|| fail("Power Save input preparation"));
                        let key = if index % 2 == 0 { "9" } else { "backspace" };
                        window.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
                    });
                    window.refresh();
                })
                .expect("the Power Save input window");
                language_wait(
                    view,
                    cx,
                    Instant::now() + Duration::from_secs(2),
                    |_| {
                        measurement::record(|m| {
                            m.power_save
                                .as_ref()
                                .is_some_and(|run| run.sample_count() > index)
                        })
                        .unwrap_or(false)
                    },
                    "a submitted Power Save keystroke",
                )
                .await;
            }
        }

        cx.update(|_, cx| {
            view.read(cx)
                .finish_perf_power_save()
                .unwrap_or_else(|| fail("100 submitted keystrokes in each Power Save phase"));
            cx.quit();
        })
        .expect("Power Save perf shutdown");
    })
}

async fn run_git_log(
    view: &Entity<Foundation>,
    cx: &mut gpui::AsyncWindowContext,
    startup_deadline: Instant,
) {
    use tempest_ui::state::measurement::GitLogReadings;

    language_wait(
        view,
        cx,
        startup_deadline,
        Foundation::perf_git_log_repo_ready,
        "the trusted Git Log fixture repository",
    )
    .await;
    let deadline = Instant::now() + Duration::from_secs(85);
    let rss_before = cx
        .update(|window, cx| {
            view.update(cx, |view, cx| view.open_perf_git_log(window, cx))
                .unwrap_or_else(|error| git_log_failed(&error))
        })
        .expect("Git Log perf window");
    let submitted_rows =
        || measurement::record(|m| m.git_log.as_ref().unwrap().rows).expect("Git Log measurement");
    language_wait(
        view,
        cx,
        deadline,
        |_| submitted_rows() > 0,
        "the first submitted Git Log page",
    )
    .await;
    cx.update(|window, _| scroll_git_log_frame(window, view.clone(), 1))
        .expect("Git Log scroll window");
    language_wait(
        view,
        cx,
        deadline,
        |_| git_log_scroll_samples() >= GitLogReadings::SCROLL_SAMPLES,
        "300 submitted Git Log scroll frames",
    )
    .await;

    loop {
        let rows = submitted_rows();
        if rows >= GitLogReadings::ROWS {
            break;
        }
        cx.update(|window, cx| {
            require_foreground(window);
            view.update(cx, |view, cx| view.scroll_perf_git_log(rows - 1, cx));
        })
        .expect("Git Log page scroll");
        language_wait(
            view,
            cx,
            deadline,
            |_| submitted_rows() > rows,
            "the next submitted Git Log page",
        )
        .await;
    }
    cx.update(|_, cx| {
        view.read(cx)
            .finish_perf_git_log(rss_before)
            .unwrap_or_else(|error| git_log_failed(&error));
        cx.quit();
    })
    .expect("Git Log perf shutdown");
}

fn git_log_scroll_samples() -> usize {
    measurement::record(|m| m.git_log.as_ref().unwrap().scroll_ms.len())
        .expect("Git Log measurement")
}

fn scroll_git_log_frame(window: &mut Window, view: Entity<Foundation>, row: usize) {
    use tempest_ui::state::measurement::GitLogReadings;

    window.on_next_frame(move |window, cx| {
        require_foreground(window);
        measurement::collect(cx);
        if git_log_scroll_samples() >= GitLogReadings::SCROLL_SAMPLES {
            return;
        }
        view.update(cx, |view, cx| view.scroll_perf_git_log(row, cx));
        scroll_git_log_frame(window, view, row + 1);
        window.refresh();
    });
}

fn git_log_failed(reason: &str) -> ! {
    eprintln!("tempest-perf-failed: perf-git-log {reason}");
    std::process::exit(1)
}

fn run_postfix<'a>(
    view: &'a Entity<Foundation>,
    cx: &'a mut gpui::AsyncWindowContext,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'a>> {
    use tempest_ui::state::measurement::{POSTFIX_SAMPLES, PostfixReadings};

    Box::pin(async move {
        let deadline = Instant::now() + Duration::from_secs(165);
        let root = std::path::PathBuf::from(std::env::args_os().nth(1).expect("perf fixture root"));
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.open_document(root.join("src/compiler/checker.ts"), cx)
            });
        })
        .expect("postfix fixture open");
        language_wait(
            view,
            cx,
            deadline,
            |view| {
                view.documents_ready()
                    && view.language_server_settled()
                    && view.language_server_progress_seen()
            },
            "postfix fixture and TypeScript readiness",
        )
        .await;
        cx.update(|window, cx| {
            require_foreground(window);
            view.update(cx, |view, cx| view.seed_perf_postfix(window, cx));
        })
        .expect("postfix fixture seed");
        measurement::record(|m| m.postfix = Some(PostfixReadings::default()));

        for sample in 0..POSTFIX_SAMPLES {
            // Alternate which phase runs first to spread out server warmup.
            for enabled in [sample % 2 != 0, sample % 2 == 0] {
                let first_frames = measurement::record(|m| m.completion_show_ms.len()).unwrap();
                let held = cx
                    .update(|window, cx| {
                        require_foreground(window);
                        view.update(cx, |view, cx| view.request_perf_postfix(enabled, cx))
                    })
                    .expect("postfix completion window")
                    .unwrap_or_else(|| fail("postfix completion request"));
                language_wait(
                    view,
                    cx,
                    deadline,
                    |_| {
                        measurement::record(|m| {
                            let record = m.postfix.as_ref().unwrap();
                            m.completion_show_ms.len() > first_frames
                                && (!enabled || record.prepared.len() > sample)
                        })
                        .unwrap_or(false)
                    },
                    "postfix completion submission",
                )
                .await;
                drop(held);
                measurement::record(|m| {
                    let elapsed = m.completion_show_ms[first_frames];
                    let record = m.postfix.as_mut().unwrap();
                    if enabled {
                        record.on_reply_to_popup.push(elapsed);
                    } else {
                        record.off_reply_to_popup.push(elapsed);
                    }
                });
            }
        }
        measurement::record(|m| m.postfix.as_mut().unwrap().complete = true);
        gpui::AsyncApp::update(cx, |cx| cx.quit());
    })
}

fn run_safe_delete<'a>(
    view: &'a Entity<Foundation>,
    cx: &'a mut gpui::AsyncWindowContext,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'a>> {
    use tempest_ui::state::{
        measurement::SafeDeleteReadings, refactor_gen_scenes::RefactorGenScene,
    };

    Box::pin(async move {
        let root = std::path::PathBuf::from(std::env::args_os().nth(1).expect("perf fixture root"));
        let deadline = Instant::now() + Duration::from_secs(30);
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.prepare_refactor_gen_scene_driver(
                    Some(RefactorGenScene::SafeDeleteSymbol),
                    cx,
                );
                view.open_document(root.join("src/refactor-gen/legacy-report.ts"), cx);
            })
        })
        .expect("open Safe Delete fixture");
        language_wait(
            view,
            cx,
            deadline,
            |view| view.documents_ready() && view.active_syntax_ready(),
            "Safe Delete fixture syntax",
        )
        .await;
        debug_perf_frame(
            view,
            cx,
            deadline,
            |view, window, cx| view.start_perf_safe_delete(window, cx),
            || {
                measurement::record(|m| {
                    m.safe_delete
                        .as_ref()
                        .is_some_and(|run| run.dialog_ready_ms.is_some())
                })
                .unwrap_or(false)
            },
            "the submitted Safe Delete dialog",
        )
        .await;
        cx.update(|window, cx| {
            view.update(cx, |view, cx| view.perf_safe_delete_view_usages(window, cx))
        })
        .expect("view the Safe Delete usages");
        language_wait(
            view,
            cx,
            deadline,
            Foundation::perf_safe_delete_find_ready,
            "5,000 classified Safe Delete results",
        )
        .await;
        for index in 0..SafeDeleteReadings::SCROLL_SAMPLES {
            debug_perf_frame(
                view,
                cx,
                deadline,
                move |view, _, cx| view.perf_safe_delete_scroll((index + 1) * 137, cx),
                || {
                    measurement::record(|m| m.safe_delete.as_ref().unwrap().scroll_ms.len() > index)
                        .unwrap_or(false)
                },
                "a submitted Safe Delete Find tree scroll frame",
            )
            .await;
        }
        cx.update(|_, cx| {
            measurement::collect(cx);
            measurement::record(|m| m.safe_delete.as_mut().unwrap().complete = true);
            cx.quit();
        })
        .expect("Safe Delete perf shutdown");
    })
}

fn run_web<'a>(
    view: &'a Entity<Foundation>,
    cx: &'a mut gpui::AsyncWindowContext,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'a>> {
    Box::pin(async move {
        cx.update(|window, cx| {
            require_foreground(window);
            view.update(cx, |view, cx| view.open_perf_web_css(cx))
                .unwrap_or_else(|| fail("the prepared web project"));
        })
        .expect("web perf window");
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(10),
            Foundation::perf_web_css_ready,
            "a highlighted perf/large.css frame (run fixtures/web-sample/prepare.sh first)",
        )
        .await;
        // Debug builds can submit 300 frames before 300 distinct swatch
        // viewports have moved. Keep the release scroll window at ten seconds.
        let scroll_duration = if cfg!(debug_assertions) {
            Duration::from_secs(15)
        } else {
            SCROLL_DURATION
        };
        cx.update(|window, cx| {
            view.read(cx)
                .start_perf_swatch_scroll()
                .unwrap_or_else(|| fail("web swatch scroll measurement"));
            begin_scroll(window, view.clone(), Some(false), false, scroll_duration);
        })
        .expect("web scroll window");
        language_wait(
            view,
            cx,
            Instant::now() + scroll_duration + Duration::from_secs(1),
            |_| {
                tempest_ui::web_perf::css_scroll_complete()
                    && tempest_ui::web_perf::swatch_scroll_complete()
            },
            "300 submitted CSS scroll frames with visible swatches",
        )
        .await;
        tempest_ui::web_perf::measure_structure_and_index(view, cx)
            .await
            .unwrap_or_else(|reason| fail(reason));
        measure_web_swatch_keys(view, cx).await;
        measure_web_picker_drag(view, cx).await;
        measure_web_tailwind_completion(view, cx).await;
        tempest_ui::web_perf::measure_html_tag_keys(view, cx)
            .await
            .unwrap_or_else(|reason| fail(reason));
        tempest_ui::web_perf::measure_emmet_tabs(view, cx)
            .await
            .unwrap_or_else(|reason| fail(reason));
        cx.update(|_, cx| cx.quit()).expect("web perf shutdown");
    })
}

async fn measure_web_swatch_keys(view: &Entity<Foundation>, cx: &mut gpui::AsyncWindowContext) {
    use tempest_ui::{state::measurement::InlayReadings, web_perf};

    cx.update(|window, cx| {
        require_foreground(window);
        view.update(cx, |view, cx| view.prepare_perf_swatch_typing(window, cx))
            .unwrap_or_else(|| fail("a visible CSS colour literal for typing"));
    })
    .expect("web swatch typing window");
    for index in 0..InlayReadings::KEY_SAMPLES {
        let owner = view.clone();
        cx.update(|window, _| {
            window.on_next_frame(move |window, cx| {
                require_foreground(window);
                owner
                    .read(cx)
                    .request_perf_swatch_key()
                    .unwrap_or_else(|| fail("web swatch keystroke measurement"));
                let key = if index.is_multiple_of(2) {
                    "9"
                } else {
                    "backspace"
                };
                window.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
            });
            window.refresh();
        })
        .expect("web swatch typing window");
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(2),
            |_| web_perf::swatch_keys_submitted() > index,
            &format!(
                "submitted CSS keystroke {} with visible swatches",
                index + 1
            ),
        )
        .await;
    }
    web_perf::finish_perf_swatches().unwrap_or_else(|reason| fail(reason));
}

async fn measure_web_picker_drag(view: &Entity<Foundation>, cx: &mut gpui::AsyncWindowContext) {
    use gpui::{MouseMoveEvent, MouseUpEvent, point};
    use tempest_ui::web_perf::{PICKER_DRAG_SAMPLES, picker_drag_frames_submitted};

    cx.update(|window, cx| {
        view.update(cx, |view, cx| view.prepare_perf_picker_drag(window, cx))
            .unwrap_or_else(|| fail("a visible CSS swatch for the picker drag"));
    })
    .expect("web picker window");
    language_wait(
        view,
        cx,
        Instant::now() + Duration::from_secs(2),
        |view| view.perf_picker_hue_bounds().is_some(),
        "a painted hue slider",
    )
    .await;
    for index in 0..PICKER_DRAG_SAMPLES {
        cx.update(|window, cx| {
            require_foreground(window);
            let track = view
                .read(cx)
                .perf_picker_hue_bounds()
                .unwrap_or_else(|| fail("a painted hue slider"));
            let ratio = if index.is_multiple_of(2) { 0.75 } else { 0.25 };
            let position = point(track.left() + track.size.width * ratio, track.center().y);
            let event = if index == 0 {
                PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Left,
                    position,
                    click_count: 1,
                    ..Default::default()
                })
            } else {
                PlatformInput::MouseMove(MouseMoveEvent {
                    position,
                    pressed_button: Some(MouseButton::Left),
                    ..Default::default()
                })
            };
            window.dispatch_event(event, cx);
            if index + 1 == PICKER_DRAG_SAMPLES {
                window.dispatch_event(
                    PlatformInput::MouseUp(MouseUpEvent {
                        position,
                        button: MouseButton::Left,
                        click_count: 1,
                        ..Default::default()
                    }),
                    cx,
                );
            }
        })
        .expect("web picker drag window");
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(2),
            |_| picker_drag_frames_submitted() > index,
            "a submitted hue drag frame",
        )
        .await;
    }
}

async fn measure_web_tailwind_completion(
    view: &Entity<Foundation>,
    cx: &mut gpui::AsyncWindowContext,
) {
    use tempest_ui::web_perf::{TAILWIND_ROWS, measure_tailwind_scroll};
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.prepare_perf_tailwind_completion(window, cx)
        });
    })
    .expect("Tailwind completion window");
    language_wait(
        view,
        cx,
        Instant::now() + Duration::from_secs(10),
        |view| {
            view.completion_state()
                .is_some_and(|state| state.visible && state.item_count == TAILWIND_ROWS)
        },
        "a submitted Tailwind completion list of 20,000 colour items",
    )
    .await;
    for key in 0..100 {
        cx.update(|window, _| completion_frame(window, view.clone(), 1, key))
            .expect("Tailwind completion filter window");
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(2),
            |_| {
                measurement::record(|m| m.completion_phases[1].samples.len() > key).unwrap_or(false)
            },
            "a filtered Tailwind completion frame",
        )
        .await;
    }
    if !measurement::record(|m| {
        m.completion_phase = None;
        m.finish_completion_phase(1) && m.completion_phases[1].item_count == TAILWIND_ROWS
    })
    .unwrap_or(false)
    {
        fail("100 valid submitted filter frames for the 20,000-row Tailwind list");
    }
    measure_tailwind_scroll(view, cx)
        .await
        .unwrap_or_else(|reason| fail(reason));
}

#[test]
fn the_in_memory_driver_routes_perf_web_to_its_workload() {
    let scene = tempest_ui::state::scenes::find("perf-web").unwrap();
    assert_eq!(scene.steps, &[tempest_ui::state::scenes::Step::ShowShell]);
    let run = in_memory_workload(scene.name).expect("web perf driver");
    assert!(std::ptr::fn_addr_eq(run, run_web as InMemoryWorkload));
}

mod test_debug;
fn run_code_vision<'a>(
    view: &'a Entity<Foundation>,
    cx: &'a mut gpui::AsyncWindowContext,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'a>> {
    use tempest_ui::state::measurement::CodeVisionReadings;

    Box::pin(async move {
        let root = std::path::PathBuf::from(
            std::env::args_os()
                .nth(1)
                .expect("Code Vision fixture root"),
        );
        let path = cx
            .background_executor()
            .spawn(async move {
                let path = root.canonicalize()?.join("vision-stress.ts");
                std::fs::write(&path, code_vision_fixture())?;
                Ok::<_, std::io::Error>(path)
            })
            .await
            .unwrap_or_else(|error| fail(&format!("Code Vision fixture: {error}")));
        cx.update(|_, cx| view.update(cx, |view, cx| view.open_document(path.clone(), cx)))
            .expect("Code Vision perf window");
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(10),
            |view| view.perf_editor_document(&path).is_some() && view.active_syntax_ready(),
            "the parsed Code Vision fixture",
        )
        .await;
        cx.update(|window, cx| {
            require_foreground(window);
            view.update(cx, |view, cx| view.begin_perf_code_vision(window, cx))
                .unwrap_or_else(|error| fail(error));
        })
        .expect("Code Vision perf window");
        for on in [true, false] {
            if !on {
                cx.update(|_, cx| {
                    view.update(cx, |view, cx| view.set_perf_code_vision_phase(false, cx))
                })
                .expect("Code Vision baseline window");
            }
            language_wait(
                view,
                cx,
                Instant::now() + Duration::from_secs(5),
                |_| {
                    measurement::record(|m| m.code_vision.as_ref().unwrap().ready())
                        .unwrap_or(false)
                },
                "a submitted Code Vision editor frame for the phase",
            )
            .await;
            cx.update(|window, _| scroll_code_vision(window, view.clone(), 0))
                .expect("Code Vision scrolling window");
            if let Err(overrun) = wait_for_language(
                view,
                cx,
                (Instant::now() + Duration::from_secs(20)).into(),
                |_| code_vision_scroll_step() == CodeVisionReadings::SCROLL_SAMPLES,
                "300 submitted Code Vision scroll frames",
            )
            .await
            {
                let mode = if on { "on" } else { "off" };
                fail(&format!(
                    "{overrun} with Code Vision {mode} at {} frames",
                    code_vision_scroll_step()
                ));
            }
        }
        cx.update(|_, cx| {
            view.read(cx)
                .finish_perf_code_vision()
                .unwrap_or_else(|error| fail(error));
            cx.quit();
        })
        .expect("Code Vision perf shutdown");
    })
}

fn code_vision_scroll_step() -> usize {
    measurement::record(|m| m.code_vision.as_ref().unwrap().scroll_step()).unwrap_or(0)
}

fn scroll_code_vision(window: &Window, view: Entity<Foundation>, requested: usize) {
    use tempest_ui::state::measurement::CodeVisionReadings;

    window.on_next_frame(move |window, cx| {
        require_foreground(window);
        measurement::collect(cx);
        let step = code_vision_scroll_step();
        if step == CodeVisionReadings::SCROLL_SAMPLES {
            return;
        }
        if step == requested {
            let next = step + 1;
            view.update(cx, |view, cx| view.scroll_perf_code_vision(next, cx));
            scroll_code_vision(window, view, next);
        } else {
            // Leave the last paint intact until the journal records its submission.
            scroll_code_vision(window, view, requested);
        }
    });
}

fn code_vision_fixture() -> String {
    use std::fmt::Write as _;
    use tempest_ui::state::measurement::CodeVisionReadings;

    let mut text = String::new();
    let mut declaration = 0;
    for line in 0..CodeVisionReadings::SOURCE_LINES {
        if line > 0 {
            text.push('\n');
        }
        if line == declaration * CodeVisionReadings::SOURCE_LINES / CodeVisionReadings::DECLARATIONS
        {
            write!(
                &mut text,
                "export function item{declaration}(): number {{ return {declaration}; }}"
            )
            .unwrap();
            declaration += 1;
        } else {
            text.push_str("// Code Vision scrolling fixture");
        }
    }
    text
}

#[test]
fn perf_code_vision_routes_to_the_workload_and_generates_the_pinned_shape() {
    let run = in_memory_workload("perf-code-vision").expect("Code Vision perf driver");
    assert!(std::ptr::fn_addr_eq(
        run,
        run_code_vision as InMemoryWorkload
    ));
    let scene = tempest_ui::state::scenes::find("perf-code-vision").unwrap();
    assert!(scene.tree_required);
    let source = code_vision_fixture();
    assert_eq!(source.lines().count(), 5_000);
    assert_eq!(
        source
            .lines()
            .filter(|line| line.starts_with("export function item"))
            .count(),
        800
    );
}

fn run_navigation_dropdown<'a>(
    view: &'a Entity<Foundation>,
    cx: &'a mut gpui::AsyncWindowContext,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'a>> {
    use tempest_ui::state::measurement::NavigationDropdownReadings;

    Box::pin(async move {
        let folder = std::path::PathBuf::from(
            std::env::args_os()
                .nth(1)
                .expect("Navigation Bar fixture root"),
        )
        .join("navigation-stress");
        let file = folder.join("entry-0000.txt");
        cx.background_executor()
            .spawn(async move {
                std::fs::create_dir(&folder)?;
                for index in 0..NavigationDropdownReadings::FILE_COUNT {
                    std::fs::write(folder.join(format!("entry-{index:04}.txt")), "")?;
                }
                Ok::<_, std::io::Error>(())
            })
            .await
            .unwrap_or_else(|error| fail(&format!("Navigation Bar fixture: {error}")));
        cx.update(|_, cx| view.update(cx, |view, cx| view.open_document(file, cx)))
            .expect("Navigation Bar project window");
        let deadline = Instant::now() + Duration::from_secs(10);
        language_wait(
            view,
            cx,
            deadline,
            Foundation::documents_ready,
            "Navigation Bar fixture file",
        )
        .await;
        cx.update(|window, cx| {
            require_foreground(window);
            window.dispatch_keystroke(gpui::Keystroke::parse("alt-home").unwrap(), cx);
        })
        .expect("Navigation Bar focus");
        loop {
            let opened = cx
                .update(|window, cx| {
                    require_foreground(window);
                    view.update(cx, |view, cx| {
                        view.open_perf_navigation_dropdown(window, cx)
                    })
                })
                .expect("Navigation Bar dropdown window");
            if opened {
                break;
            }
            WaitBudget::from(deadline).check("Navigation Bar file crumb");
            cx.background_executor()
                .timer(Duration::from_millis(2))
                .await;
        }
        loop {
            let submitted = cx
                .update(|window, cx| {
                    require_foreground(window);
                    measurement::collect(cx);
                    measurement::record(|m| {
                        m.navigation_dropdown
                            .as_ref()
                            .is_some_and(|reading| reading.open_to_frame_ms.is_some())
                    })
                    .unwrap_or(false)
                })
                .expect("Navigation Bar dropdown window");
            if submitted {
                break;
            }
            WaitBudget::from(deadline).check("submitted dropdown with 5,000 entries");
            cx.background_executor()
                .timer(Duration::from_millis(2))
                .await;
        }
        cx.update(|_, cx| cx.quit())
            .expect("Navigation Bar perf shutdown");
    })
}

#[test]
fn additional_nav_workbench_perf_routes_to_a_project_workload() {
    let run = in_memory_workload("perf-navigation-dropdown").expect("Navigation Bar perf driver");
    assert!(std::ptr::fn_addr_eq(
        run,
        run_navigation_dropdown as InMemoryWorkload
    ));
    let scene = tempest_ui::state::scenes::find("perf-navigation-dropdown").unwrap();
    assert!(scene.tree_required);
}

fn run_frameworks<'a>(
    view: &'a Entity<Foundation>,
    cx: &'a mut gpui::AsyncWindowContext,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'a>> {
    Box::pin(async move {
        let workload = cx
            .update(|window, cx| {
                require_foreground(window);
                view.update(cx, |view, cx| view.open_perf_sfc(window, cx))
                    .unwrap_or_else(|error| fail(&error))
            })
            .expect("frameworks perf window");
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(10),
            Foundation::perf_sfc_ready,
            "the generated Vue document and its syntax",
        )
        .await;
        let duration = Duration::from_secs(15);
        let end = cx
            .update(|window, _| {
                begin_scroll(window, view.clone(), Some(false), false, duration);
                Instant::now() + duration
            })
            .expect("frameworks scroll window");
        language_wait(
            view,
            cx,
            end + Duration::from_secs(2),
            |_| {
                Instant::now() >= end
                    && measurement::record(|record| record.scroll_samples.len() >= 300)
                        .unwrap_or(false)
            },
            "300 submitted Vue scroll frames",
        )
        .await;

        let script = sfc_typing(view, cx, workload.script_position).await;
        let template = sfc_typing(view, cx, workload.template_position).await;
        let (watchers_save_ms, watchers_frames) = measure_file_watchers(view, cx).await;
        let npm = cx
            .update(|window, cx| {
                view.update(cx, |view, cx| view.open_perf_npm(window, cx))
                    .unwrap_or_else(|error| fail(&error))
            })
            .expect("npm performance window");
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(8),
            Foundation::perf_npm_ready,
            "the npm manifest and version pills",
        )
        .await;
        let npm_typing = frameworks_typing(
            view,
            cx,
            npm.position,
            Foundation::perf_npm_version,
            Foundation::perf_npm_ready,
        )
        .await;
        tempest_ui::frameworks_perf::finish_sfc_perf(
            workload,
            script,
            template,
            watchers_save_ms,
            watchers_frames,
            npm,
            npm_typing,
        );
        cx.update(|_, cx| cx.quit())
            .expect("frameworks perf shutdown");
    })
}

async fn sfc_typing(
    view: &Entity<Foundation>,
    cx: &mut gpui::AsyncWindowContext,
    position: usize,
) -> Vec<f64> {
    frameworks_typing(
        view,
        cx,
        position,
        Foundation::perf_sfc_version,
        Foundation::perf_sfc_ready,
    )
    .await
    .ready
}

async fn frameworks_typing(
    view: &Entity<Foundation>,
    cx: &mut gpui::AsyncWindowContext,
    position: usize,
    version: fn(&Foundation) -> Option<u64>,
    ready: fn(&Foundation) -> bool,
) -> tempest_ui::frameworks_perf::TypingSamples {
    cx.update(|_, cx| view.update(cx, |view, cx| view.select_at(position, false, false, cx)))
        .expect("frameworks typing position");
    language_wait(
        view,
        cx,
        Instant::now() + Duration::from_secs(5),
        ready,
        "a highlighted viewport at the typing position",
    )
    .await;
    let mut samples = tempest_ui::frameworks_perf::TypingSamples {
        ready: Vec::with_capacity(100),
        submitted: Vec::with_capacity(100),
    };
    for index in 0..100 {
        let (started, prior_version, prior_keys) = cx
            .update(|window, cx| {
                require_foreground(window);
                let prior_version = version(view.read(cx)).unwrap();
                let prior_keys =
                    measurement::record(|record| record.keystroke_samples.len()).unwrap();
                let stroke = if index % 2 == 0 { "x" } else { "backspace" };
                let started = Instant::now();
                window.dispatch_keystroke(gpui::Keystroke::parse(stroke).unwrap(), cx);
                (started, prior_version, prior_keys)
            })
            .expect("frameworks typing window");
        language_wait(
            view,
            cx,
            started + Duration::from_secs(2),
            |view| {
                version(view).is_some_and(|version| version > prior_version)
                    && ready(view)
                    && measurement::record(|record| record.keystroke_samples.len() > prior_keys)
                        .unwrap_or(false)
            },
            "a submitted frameworks keystroke",
        )
        .await;
        samples.ready.push(started.elapsed().as_secs_f64() * 1_000.);
        samples
            .submitted
            .push(measurement::record(|record| record.keystroke_samples[prior_keys]).unwrap());
    }
    samples
}

async fn measure_file_watchers(
    view: &Entity<Foundation>,
    cx: &mut gpui::AsyncWindowContext,
) -> (f64, Vec<f64>) {
    use gpui::profiler::{FrameEvent, FrameTimingCollector};

    cx.update(|window, cx| {
        view.update(cx, |view, cx| view.prepare_perf_watcher(window, cx))
            .unwrap_or_else(|error| fail(&error));
    })
    .expect("watcher perf fixture window");
    language_wait(
        view,
        cx,
        Instant::now() + Duration::from_secs(5),
        |view| view.server_trust() == Some(true) || view.trust_dialog_visible(),
        "the isolated watcher fixture trust",
    )
    .await;
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            if view.trust_dialog_visible() {
                view.answer_folder_trust(true, cx);
            }
        });
    })
    .expect("watcher perf trust window");
    language_wait(
        view,
        cx,
        Instant::now() + Duration::from_secs(8),
        Foundation::perf_watcher_ready,
        "the trusted watcher and its input document",
    )
    .await;
    let save = cx
        .update(|_, cx| view.update(cx, Foundation::save_perf_watcher_document))
        .expect("watcher perf save window");
    language_wait(
        view,
        cx,
        save + Duration::from_secs(5),
        |view| view.perf_watcher_started().is_some(),
        "the watcher tool start",
    )
    .await;
    let started = cx
        .update(|window, cx| {
            view.update(cx, |view, cx| {
                view.show_perf_watcher_console(window, cx);
                view.perf_watcher_started().unwrap()
            })
        })
        .expect("watcher perf console window");
    let window_id = cx
        .update(|window, _| window.window_handle().window_id())
        .unwrap();
    let mut timings = FrameTimingCollector::new();
    let payload = "styles/Watcher.scss · compiled the generated stylesheet\r\n".repeat(64);
    let mut samples = Vec::with_capacity(300);
    for _ in 0..300 {
        let fed = cx
            .update(|window, cx| {
                require_foreground(window);
                let fed = Instant::now();
                view.update(cx, |view, cx| {
                    view.stream_perf_watcher_console(payload.as_bytes(), cx)
                });
                fed
            })
            .expect("watcher perf stream window");
        let mut draw_at = None;
        'frame: loop {
            for event in timings.collect_unseen() {
                match event {
                    FrameEvent::Draw(frame)
                        if frame.window_id == window_id && frame.draw_start >= fed =>
                    {
                        draw_at = Some(frame.draw_start);
                    }
                    FrameEvent::Present(frame) if frame.window_id == window_id => {
                        if let Some(draw_at) = draw_at {
                            samples.push(
                                frame.present_end.duration_since(draw_at).as_secs_f64() * 1_000.,
                            );
                            break 'frame;
                        }
                    }
                    _ => (),
                }
            }
            if fed.elapsed() > Duration::from_secs(2) {
                fail("a submitted Run console frame after a watcher output chunk");
            }
            cx.background_executor()
                .timer(Duration::from_millis(2))
                .await;
        }
    }
    (started.duration_since(save).as_secs_f64() * 1_000., samples)
}

fn run_python_typing<'a>(
    view: &'a Entity<Foundation>,
    cx: &'a mut gpui::AsyncWindowContext,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'a>> {
    Box::pin(async move {
        cx.update(|window, cx| {
            require_foreground(window);
            view.update(cx, |view, cx| view.open_python_typing(window, cx))
                .unwrap_or_else(|error| fail(&error));
        })
        .expect("Python typing window");
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(10),
            Foundation::python_typing_ready,
            "the generated Python document and its syntax",
        )
        .await;
        let mut samples = Vec::with_capacity(100);
        for _ in 0..50 {
            cx.update(|_, cx| view.update(cx, |view, cx| view.reset_python_typing_clause(cx)))
                .expect("prepare the Python clause");
            language_wait(
                view,
                cx,
                Instant::now() + Duration::from_secs(5),
                Foundation::python_typing_ready,
                "syntax at the Python typing position",
            )
            .await;
            for (stroke, entered) in [(":", false), ("enter", true)] {
                let prior = cx
                    .update(|window, _| {
                        let prior = measurement::record(|record| record.keystroke_samples.len())
                            .expect("Python typing measurement");
                        window.on_next_frame(move |window, cx| {
                            require_foreground(window);
                            let key = gpui::Keystroke::parse(stroke).unwrap();
                            if !window.dispatch_keystroke(key, cx) {
                                fail("the Python typing key was handled");
                            }
                        });
                        prior
                    })
                    .expect("Python typing window");
                language_wait(
                    view,
                    cx,
                    Instant::now() + Duration::from_secs(3),
                    |view| {
                        view.python_typing_input_ready(entered)
                            && measurement::record(|record| {
                                record.keystroke_samples.len() == prior + 1
                            })
                            .unwrap_or(false)
                    },
                    "a submitted and highlighted Python keystroke",
                )
                .await;
                samples
                    .push(measurement::record(|record| record.keystroke_samples[prior]).unwrap());
            }
            language_wait(
                view,
                cx,
                Instant::now() + Duration::from_secs(5),
                Foundation::python_typing_outline_ready,
                "the updated Python breadcrumb path",
            )
            .await;
        }
        tempest_ui::python_perf::finish_python_typing(&samples);
        cx.update(|_, cx| cx.quit())
            .expect("Python typing shutdown");
    })
}

fn run_rust<'a>(
    view: &'a Entity<Foundation>,
    cx: &'a mut gpui::AsyncWindowContext,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'a>> {
    use tempest_ui::rust_perf::{KEYS, filters_completed, request_structure};

    Box::pin(async move {
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(5),
            |view| view.server_trust() == Some(false),
            "the untrusted Rust performance project",
        )
        .await;
        cx.update(|_, cx| {
            view.update(cx, Foundation::open_perf_rust)
                .unwrap_or_else(|error| fail(error));
        })
        .expect("Rust performance window");
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(20),
            Foundation::perf_rust_outline_ready,
            "the highlighted Rust file and its local outline",
        )
        .await;
        cx.update(|window, cx| {
            view.update(cx, |view, cx| view.show_perf_rust_structure(window, cx))
                .unwrap_or_else(|error| fail(error));
        })
        .expect("Rust Structure window");
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(10),
            Foundation::perf_rust_structure_ready,
            "the adopted Rust Structure and symbol breadcrumbs",
        )
        .await;
        let workload = cx
            .update(|_, cx| view.read(cx).begin_perf_rust_typing())
            .expect("Rust typing window")
            .unwrap_or_else(|| fail("the Rust typing workload"));
        for index in 0..KEYS {
            let key = if index.is_multiple_of(2) {
                "x"
            } else {
                "backspace"
            };
            cx.update(|window, _| {
                window.on_next_frame(move |window, cx| {
                    require_foreground(window);
                    window.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
                });
            })
            .expect("Rust typing window");
            language_wait(
                view,
                cx,
                Instant::now() + Duration::from_secs(5),
                |_| workload.typed(index + 1),
                "a submitted Rust editor keystroke",
            )
            .await;
        }
        language_wait(
            view,
            cx,
            Instant::now() + Duration::from_secs(10),
            Foundation::perf_rust_structure_ready,
            "Structure and breadcrumbs for the edited Rust fixture",
        )
        .await;
        cx.update(|window, cx| {
            view.update(cx, |view, cx| view.focus_perf_structure_filter(window, cx))
        })
        .expect("Rust Structure filter");
        for index in 0..KEYS {
            let (key, query) = if index.is_multiple_of(2) {
                ("9", "9")
            } else {
                ("backspace", "")
            };
            cx.update(|window, _| {
                window.on_next_frame(move |window, cx| {
                    require_foreground(window);
                    request_structure(query);
                    window.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
                });
            })
            .expect("Rust Structure filter input");
            language_wait(
                view,
                cx,
                Instant::now() + Duration::from_secs(5),
                |_| filters_completed(index + 1),
                "an adopted Rust Structure filter",
            )
            .await;
        }
        workload.finish().unwrap_or_else(|error| fail(error));
        cx.update(|_, cx| cx.quit())
            .expect("Rust performance shutdown");
    })
}
