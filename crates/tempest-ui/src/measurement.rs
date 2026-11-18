//! Opt-in process measurement and the native frame submission journal adapter.
use crate::state::measurement::{Measurement, distribution};
use gpui::{
    App, DispatchPhase, IntoElement, KeyDownEvent, KeyUpEvent, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ScrollEvent, Window, canvas,
};
use std::{
    sync::{Mutex, OnceLock},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

struct Session {
    start: Instant,
    state: Mutex<Measurement>,
}
static SESSION: OnceLock<Option<Session>> = OnceLock::new();
pub fn init(_entry: Instant) {
    let enabled = std::env::var("TEMPEST_MEASURE").as_deref() == Ok("1");
    if enabled {
        log::set_logger(&DiagnosticLogger).expect("measurement logger");
        log::set_max_level(log::LevelFilter::Warn);
    }
    SESSION.get_or_init(|| {
        enabled.then(|| {
            let offset = std::env::var("TEMPEST_PROCESS_START_NS")
                .ok()
                .map(|value| {
                    let launch = value
                        .parse::<u128>()
                        .expect("process launch timestamp in nanoseconds");
                    let now = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap()
                        .as_nanos();
                    Duration::from_nanos(
                        u64::try_from(
                            now.checked_sub(launch)
                                .expect("process timestamp is in the future"),
                        )
                        .unwrap(),
                    )
                })
                .unwrap_or_default();
            Session {
                start: Instant::now().checked_sub(offset).unwrap(),
                state: Mutex::new(Measurement::default()),
            }
        })
    });
}
pub fn enabled() -> bool {
    SESSION.get().is_some_and(Option::is_some)
}
pub fn at(time: Instant) -> f64 {
    SESSION.get().and_then(Option::as_ref).map_or(0., |s| {
        time.saturating_duration_since(s.start).as_secs_f64() * 1000.
    })
}
pub fn now() -> f64 {
    at(Instant::now())
}
pub fn record<R>(f: impl FnOnce(&mut Measurement) -> R) -> Option<R> {
    SESSION
        .get()
        .and_then(Option::as_ref)
        .map(|s| f(&mut s.state.lock().unwrap()))
}
pub fn mark(name: &str) {
    let time = now();
    record(|m| m.startup_marks.push((name.into(), time)));
}
pub fn input() {
    let time = now();
    record(|m| m.input(time));
}
pub fn root_rows() {
    let time = now();
    record(|m| {
        m.root_rows_drawn.get_or_insert(time);
    });
}
pub fn memory(name: &str) {
    if !enabled() {
        return;
    }
    let (mb, peak) = resident_mb().expect("Mach resident memory reading");
    record(|m| {
        m.memory(name.into(), mb);
        m.peak_resident_mb = m.peak_resident_mb.max(peak);
    });
}
#[cfg(target_os = "macos")]
fn resident_mb() -> Result<(f64, f64), String> {
    unsafe extern "C" {
        static mach_task_self_: libc::mach_port_t;
    }
    let mut info = std::mem::MaybeUninit::<libc::mach_task_basic_info>::zeroed();
    let mut count = libc::MACH_TASK_BASIC_INFO_COUNT;
    // The kernel writes exactly this C record; its count is validated before use.
    let result = unsafe {
        libc::task_info(
            mach_task_self_,
            libc::MACH_TASK_BASIC_INFO,
            info.as_mut_ptr().cast(),
            &mut count,
        )
    };
    if result != libc::KERN_SUCCESS || count != libc::MACH_TASK_BASIC_INFO_COUNT {
        return Err(format!("task_info: {result}, count={count}"));
    }
    let info = unsafe { info.assume_init() };
    Ok((
        info.resident_size as f64 / 1_000_000.,
        info.resident_size_max as f64 / 1_000_000.,
    ))
}
#[cfg(not(target_os = "macos"))]
fn resident_mb() -> Result<(f64, f64), String> {
    Err("resident memory measurement currently requires macOS".into())
}

pub fn input_observer() -> impl IntoElement {
    canvas(
        |_, _, _| (),
        |_, _, window, _| {
            macro_rules! mouse {
                ($event:ty) => {
                    window.on_mouse_event(|_: &$event, phase, _, _| {
                        if phase == DispatchPhase::Capture {
                            input();
                        }
                    });
                };
            }
            mouse!(MouseDownEvent);
            mouse!(MouseUpEvent);
            mouse!(MouseMoveEvent);
            mouse!(ScrollEvent);
            window.on_key_event(|_: &KeyDownEvent, phase, _, _| {
                if phase == DispatchPhase::Capture {
                    input();
                }
            });
            window.on_key_event(|_: &KeyUpEvent, phase, _, _| {
                if phase == DispatchPhase::Capture {
                    input();
                }
            });
        },
    )
}
struct SubmissionJournal {
    collector: gpui::profiler::FrameTimingCollector,
    drawn: Option<gpui::profiler::FrameTiming>,
    window_id: gpui::WindowId,
}
impl gpui::Global for SubmissionJournal {}
pub fn collect(cx: &mut App) {
    if !enabled() {
        return;
    }
    let journal = cx.global_mut::<SubmissionJournal>();
    for event in journal.collector.collect_unseen() {
        match event {
            gpui::profiler::FrameEvent::Draw(frame) if frame.window_id == journal.window_id => {
                journal.drawn = Some(frame)
            }
            gpui::profiler::FrameEvent::Present(frame) if frame.window_id == journal.window_id => {
                if let Some(draw) = journal.drawn.take() {
                    record(|m| {
                        if m.first_frame.is_none()
                            || frame.present_end.duration_since(draw.draw_start)
                                > Duration::from_millis(10)
                        {
                            let ms = |d: Duration| d.as_secs_f64() * 1000.;
                            m.frame_profiles.push((
                                at(draw.draw_start),
                                ms(draw.draw_duration()),
                                ms(frame.present_duration()),
                                ms(draw.phases.request_layout),
                                ms(draw.phases.prepaint),
                                ms(draw.phases.paint),
                            ));
                        }
                        m.submitted(
                            at(draw.draw_start),
                            at(frame.present_end),
                            draw.signal_at.map(at),
                            draw.refresh_interval.map(|d| d.as_secs_f64() * 1000.),
                        )
                    });
                }
            }
            _ => (),
        }
    }
}
pub fn start(window: &mut Window, cx: &mut App) {
    if !enabled() {
        return;
    }
    gpui::profiler::set_trace_enabled(true);
    cx.set_global(SubmissionJournal {
        collector: gpui::profiler::FrameTimingCollector::new(),
        drawn: None,
        window_id: window.window_handle().window_id(),
    });
    window
        .spawn(cx, async move |cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(2))
                    .await;
                if cx.update(|_, cx| collect(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
}
struct DiagnosticLogger;
impl log::Log for DiagnosticLogger {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::Level::Warn
    }
    fn log(&self, value: &log::Record<'_>) {
        if self.enabled(value.metadata()) {
            let text = value.args().to_string();
            if [
                "skipped a frame",
                "failed to retrieve next drawable",
                "failed to render:",
                "draw() called on headless",
            ]
            .iter()
            .any(|error| text.contains(error))
            {
                record(|m| m.submission_errors.push(text.clone()));
            }
            eprintln!(
                "tempest-diagnostic {} {}: {text}",
                value.level(),
                value.target()
            );
        }
    }
    fn flush(&self) {}
}
pub fn report() {
    if !enabled() {
        return;
    }
    memory("exit");
    record(|m| {
        eprintln!(
            "tempest-measure block=3 {}",
            serde_json::to_string(&distribution(&m.input_samples)).unwrap()
        );
        eprintln!(
            "tempest-measure block=4 first_frame_ms={:?} interactive_ms={:?}",
            m.first_frame, m.interactive
        );
        eprintln!(
            "tempest-measure block=5 {}",
            serde_json::to_string(&m.files).unwrap()
        );
        eprintln!(
            "tempest-measure block=6 {} ticks={} missed={}",
            serde_json::to_string(&distribution(&m.scroll_samples)).unwrap(),
            m.scroll_ticks,
            m.scroll_ticks_missed
        );
        eprintln!(
            "tempest-measure block=7 {} peak_mb={:.3}",
            serde_json::to_string(&m.memory).unwrap(),
            m.peak_resident_mb
        );
        eprintln!(
            "tempest-measure block=8 requests={} largest={} longest_ms={:.3}",
            m.listings_requested,
            m.listings.iter().map(|l| l.entries).max().unwrap_or(0),
            m.listings
                .iter()
                .map(|l| l.background_finished - l.background_started)
                .fold(0., f64::max)
        );
        eprintln!(
            "tempest-measure listings {}",
            serde_json::to_string(&m.listings).unwrap()
        );
        eprintln!("tempest-measure-json {}", serde_json::to_string(m).unwrap());
    });
}
