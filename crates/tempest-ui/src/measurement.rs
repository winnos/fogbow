//! Opt-in process measurement and the native frame submission journal adapter.
use crate::state::measurement::{Measurement, distribution};
use gpui::{
    App, DispatchPhase, IntoElement, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ScrollEvent,
    Window, canvas,
};
use std::{
    sync::{Mutex, OnceLock},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub struct WorkSpan {
    scope: &'static str,
    started: Option<(Instant, f64)>,
}
impl WorkSpan {
    pub fn new(scope: &'static str) -> Self {
        Self {
            scope,
            started: with_session(|session| {
                (session.detailed
                    || scope.starts_with("shell.")
                    || scope.starts_with("startup.")
                    || (session.large_untracked && scope == "git.status"))
                    .then(|| (Instant::now(), thread_cpu_ms()))
            })
            .flatten(),
        }
    }
}
impl Drop for WorkSpan {
    fn drop(&mut self) {
        if let Some((start, cpu)) = self.started {
            let wall_ms = start.elapsed().as_secs_f64() * 1000.;
            let cpu_ms = thread_cpu_ms() - cpu;
            record(|m| {
                m.work_profiles
                    .push(crate::state::measurement::WorkProfile {
                        scope: self.scope,
                        start: at(start),
                        wall_ms,
                        cpu_ms,
                    })
            });
        }
    }
}
fn thread_cpu_ms() -> f64 {
    let mut time = std::mem::MaybeUninit::<libc::timespec>::uninit();
    // clock_gettime initializes the complete timespec on success.
    let result = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, time.as_mut_ptr()) };
    assert_eq!(result, 0, "thread CPU clock");
    let time = unsafe { time.assume_init() };
    time.tv_sec as f64 * 1000. + time.tv_nsec as f64 / 1_000_000.
}

/// Instruments existing elements without changing their layout or identity.
pub fn profiled(element: impl IntoElement, scopes: [&'static str; 3]) -> gpui::AnyElement {
    profiled_with_frame(element, scopes, None)
}
pub fn profiled_frame(
    element: impl IntoElement,
    scopes: [&'static str; 3],
    frame_scope: &'static str,
) -> gpui::AnyElement {
    profiled_with_frame(element, scopes, Some(frame_scope))
}
fn profiled_with_frame(
    element: impl IntoElement,
    scopes: [&'static str; 3],
    frame_scope: Option<&'static str>,
) -> gpui::AnyElement {
    use gpui::Element as _;
    let inner = element.into_any_element();
    if with_session(|session| session.detailed || frame_scope.is_some()).unwrap_or(false) {
        Profiled {
            inner,
            scopes,
            frame_scope,
            language: None,
        }
        .into_any()
    } else {
        inner
    }
}
struct Profiled {
    inner: gpui::AnyElement,
    scopes: [&'static str; 3],
    frame_scope: Option<&'static str>,
    language: Option<LanguagePaint>,
}
impl gpui::IntoElement for Profiled {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}
impl gpui::Element for Profiled {
    type RequestLayoutState = Option<WorkSpan>;
    type PrepaintState = ();
    fn id(&self) -> Option<gpui::ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (gpui::LayoutId, Self::RequestLayoutState) {
        let frame_span = self.frame_scope.map(WorkSpan::new);
        let _span = WorkSpan::new(self.scopes[0]);
        (self.inner.request_layout(window, cx), frame_span)
    }
    fn prepaint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        _: gpui::Bounds<gpui::Pixels>,
        _: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let _span = WorkSpan::new(self.scopes[1]);
        self.inner.prepaint(window, cx);
    }
    fn paint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        _: gpui::Bounds<gpui::Pixels>,
        frame_span: &mut Self::RequestLayoutState,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let _span = WorkSpan::new(self.scopes[2]);
        self.inner.paint(window, cx);
        if let Some(frame) = &self.language {
            record(|m| {
                m.language_painted(
                    frame.current.as_ref(),
                    frame.signature,
                    frame.usages,
                    frame.hover,
                    now(),
                );
                if let Some((paint, bounds, documentation_bounds, snippet)) = &frame.completion {
                    let mut paint = paint.clone();
                    paint.visible = paint.visible
                        && bounds.get().width > 0.
                        && bounds.get().height > 0.
                        && paint.item_count > 0;
                    if !paint.visible || documentation_bounds.get().width <= 0. {
                        paint.documentation = None;
                    }
                    if let Some(stamp) = snippet {
                        m.snippet_painted(stamp, now());
                    } else if m.snippet.is_none() {
                        m.completion_painted(paint, now());
                    }
                }
            });
        }
        drop(frame_span.take());
    }
}

struct Session {
    start: Instant,
    state: Mutex<Measurement>,
    detailed: bool,
    large_untracked: bool,
    test_debug: Mutex<TestDebugMeasurements>,
}
static SESSION: OnceLock<Option<Session>> = OnceLock::new();
static SNIPPET_MEASUREMENT: OnceLock<bool> = OnceLock::new();
#[cfg(test)]
thread_local! { static TEST_SESSION: std::cell::RefCell<Option<Session>> = const { std::cell::RefCell::new(None) }; }
fn with_session<R>(f: impl FnOnce(&Session) -> R) -> Option<R> {
    let mut f = Some(f);
    #[cfg(test)]
    if let Some(value) =
        TEST_SESSION.with(|slot| slot.borrow().as_ref().map(|s| f.take().unwrap()(s)))
    {
        return Some(value);
    }
    SESSION
        .get()
        .and_then(Option::as_ref)
        .map(|s| f.take().unwrap()(s))
}
pub fn init(_entry: Instant) {
    SNIPPET_MEASUREMENT
        .get_or_init(|| std::env::var("TEMPEST_PERF_COMPLETION_PHASE").as_deref() == Ok("snippet"));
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
            let large_untracked =
                std::env::var("TEMPEST_SCENE").as_deref() == Ok("perf-large-untracked");
            let mut measurement = Measurement::default();
            measurement.large_untracked = large_untracked.then(Default::default);
            Session {
                start: Instant::now().checked_sub(offset).unwrap(),
                state: Mutex::new(measurement),
                detailed: std::env::var("TEMPEST_PROFILE").as_deref() == Ok("1"),
                large_untracked,
                test_debug: Mutex::default(),
            }
        })
    });
}
pub fn enabled() -> bool {
    with_session(|_| true).unwrap_or(false)
}
pub fn at(time: Instant) -> f64 {
    with_session(|s| time.saturating_duration_since(s.start).as_secs_f64() * 1000.).unwrap_or(0.)
}
pub fn now() -> f64 {
    at(Instant::now())
}
pub fn record<R>(f: impl FnOnce(&mut Measurement) -> R) -> Option<R> {
    with_session(|s| f(&mut s.state.lock().unwrap()))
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
    memory_with_footprint(name, physical_footprint_mb);
}
fn memory_with_footprint(name: &str, read_footprint: impl FnOnce() -> std::io::Result<(f64, f64)>) {
    if !enabled() {
        return;
    }
    let (mb, peak) = resident_mb().expect("Mach resident memory reading");
    let footprint = read_footprint().ok().map(|(current, _)| current);
    record(|m| {
        m.memory(name.into(), mb, footprint);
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
            let at = now();
            record(|m| m.window_focus.push((at, window.is_window_active())));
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
        },
    )
}
struct SubmissionJournal {
    collector: gpui::profiler::FrameTimingCollector,
    drawn: Option<gpui::profiler::FrameTiming>,
    window_id: gpui::WindowId,
    _display_observer: gpui::Subscription,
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
                    test_debug_submitted(at(draw.draw_start), at(frame.present_end));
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
    let record_display = |window: &mut Window, cx: &mut App| {
        let id = window.display(cx).map(|display| u64::from(display.id()));
        record(|m| {
            if m.window_display_ids.last() != Some(&id) {
                m.window_display_ids.push(id);
            }
        });
    };
    record_display(window, cx);
    cx.set_global(SubmissionJournal {
        collector: gpui::profiler::FrameTimingCollector::new(),
        drawn: None,
        window_id: window.window_handle().window_id(),
        _display_observer: window.observe_window_display(record_display),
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
    if with_session(|session| session.large_untracked).unwrap_or(false) {
        let (_, peak) = physical_footprint_mb().expect("macOS peak physical footprint reading");
        record(|m| m.large_untracked.as_mut().unwrap().peak_footprint_mb = Some(peak));
    }
    record(|m| {
        eprintln!(
            "tempest-measure block=1 {}",
            serde_json::to_string(&distribution(&m.keystroke_samples)).unwrap()
        );
        eprintln!("tempest-measure block=2 n/a (no frame-presented hook)");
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
        with_session(|session| {
            let test_debug = session.test_debug.lock().unwrap();
            let report = MeasurementReport {
                measurement: m,
                test_debug: &test_debug,
            };
            eprintln!(
                "tempest-measure-json {}",
                serde_json::to_string(&report).unwrap()
            );
        });
    });
}

#[cfg(target_os = "macos")]
fn physical_footprint_mb() -> std::io::Result<(f64, f64)> {
    let mut info = std::mem::MaybeUninit::<libc::rusage_info_v4>::uninit();
    // libproc fills the V4 record on success, including the kernel's lifetime peak.
    let result = unsafe {
        libc::proc_pid_rusage(
            libc::getpid(),
            libc::RUSAGE_INFO_V4,
            info.as_mut_ptr().cast(),
        )
    };
    if result != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let info = unsafe { info.assume_init() };
    Ok((
        info.ri_phys_footprint as f64 / 1_000_000.,
        info.ri_lifetime_max_phys_footprint as f64 / 1_000_000.,
    ))
}

#[cfg(not(target_os = "macos"))]
fn physical_footprint_mb() -> std::io::Result<(f64, f64)> {
    Err(std::io::Error::other("physical footprint requires macOS"))
}

pub struct GitProbe {
    pub document: u64,
    pub version: u64,
    pub count: usize,
    pub fresh: bool,
    pub head: usize,
}

impl crate::foundation::Foundation {
    pub fn begin_perf_git(&mut self, cx: &mut gpui::Context<Self>) -> Option<usize> {
        use crate::state::git_markers::Base;
        use std::fmt::Write as _;
        let doc = self.documents.get_mut(self.documents.active?)?;
        if !enabled() || !doc.path.ends_with("src/compiler/checker.ts") || doc.dirty {
            return None;
        }
        let buffer = doc.buffer.as_ref()?;
        let row = (buffer.line_count() / 2..buffer.line_count()).find(|&row| {
            row % 50 != 25 && buffer.line(row).is_some_and(|line| line.len_bytes() > 1)
        })?;
        let pin = buffer.line_to_byte(row);
        let content = buffer.to_string();
        let mut base = String::with_capacity(content.len());
        for (line_number, line) in content.split_inclusive('\n').enumerate() {
            if line_number % 50 == 25 {
                write!(base, "// Tempest Git perf baseline {line_number}")
                    .expect("write to string");
                if line.ends_with('\n') {
                    base.push('\n');
                }
            } else {
                base.push_str(line);
            }
        }
        self.git.perf_marker_document = Some(doc.id);
        self.git.marker_root = doc.path.parent().map(ToOwned::to_owned);
        doc.changes.base = Some(std::sync::Arc::new(Base {
            head: Some(base.into_bytes()),
            ..Base::default()
        }));
        record(|m| m.git = Some(Default::default()))?;
        self.sync_git_markers(cx);
        Some(pin)
    }

    pub fn perf_git_probe(&self) -> Option<GitProbe> {
        let id = self.git.perf_marker_document?;
        let doc = self.documents.active().filter(|doc| doc.id == id)?;
        Some(GitProbe {
            document: doc.id,
            version: doc.version,
            count: doc.changes.rows().len(),
            fresh: doc.changes.computed == Some(doc.changes.generation),
            head: doc.selections.selections.first()?.head,
        })
    }

    pub fn begin_perf_git_typing(&self) -> Option<()> {
        let probe = self
            .perf_git_probe()
            .filter(|probe| probe.fresh && probe.count >= 1000)?;
        record(|m| {
            let git = m.git.as_mut().expect("Git measurement");
            git.initial_marker_count = probe.count;
            git.sample_start = Some(m.keystroke_samples.len());
        })
    }

    pub fn finish_perf_git_typing(&self) -> Result<(), &'static str> {
        let probe = self
            .perf_git_probe()
            .filter(|probe| probe.fresh && probe.count >= 1000)
            .ok_or("missing final classified markers")?;
        record(|m| {
            let git = m.git.as_mut().ok_or("missing Git measurements")?;
            let start = git.sample_start.ok_or("typing phase did not start")?;
            if m.keystroke_samples.len() - start < 100 || git.recompute_ms.is_empty() {
                return Err("insufficient submitted keystrokes or background recomputes");
            }
            git.final_marker_count = probe.count;
            git.keystroke_ms = m.keystroke_samples[start..].to_vec();
            Ok(())
        })
        .ok_or("measurement disabled")?
    }

    pub fn begin_perf_git_diff(&mut self, cx: &mut gpui::Context<Self>) -> Option<()> {
        let doc = self.documents.get(self.git.perf_marker_document?)?;
        let before = doc.changes.base.clone()?;
        let after = doc.buffer.as_ref()?.snapshot();
        self.open_perf_diff(doc.path.clone(), before, after, cx);
        Some(())
    }

    pub fn perf_git_diff_ready(&self, mode: crate::state::git_view::DiffMode) -> bool {
        let Some(doc) = self.documents.active() else {
            return false;
        };
        let Some(tab) = doc.diff() else { return false };
        let Some(Ok(data)) = &tab.content else {
            return false;
        };
        self.diff_ui(doc.id).is_some_and(|ui| ui.perf)
            && tab.mode == mode
            && data.hunks >= 1000
            && data.layout(mode).rows.len() >= 50_000
    }

    pub fn scroll_perf_git_diff(&mut self, step: usize, cx: &mut gpui::Context<Self>) {
        if let Some(ui) = self.documents.active.and_then(|id| self.diff_ui(id)) {
            ui.scroll
                .scroll_to_item_strict(step * 24, gpui::ScrollStrategy::Top);
            cx.notify();
        }
    }

    pub fn toggle_perf_git_diff(&mut self, cx: &mut gpui::Context<Self>) {
        self.toggle_diff_layout(cx);
    }

    pub fn open_perf_merge_view(&mut self, cx: &mut gpui::Context<Self>) -> Option<()> {
        use crate::state::{git_view::GitView, merge::MergeTab};
        let doc = self.documents.get(self.git.perf_marker_document?)?;
        let path = doc.path.clone();
        let (buffer, tab) = MergeTab::from_perf_source(path.clone(), doc.buffer.as_ref()?);
        if tab.chunks.len() < 200 {
            return None;
        }
        let id = self.documents.open_view(path, GitView::Merge(tab));
        self.documents.get_mut(id)?.buffer = Some(buffer);
        self.ensure_active_tab_visible();
        cx.notify();
        Some(())
    }

    pub fn scroll_perf_git_merge(&mut self, step: usize, cx: &mut gpui::Context<Self>) {
        if self
            .documents
            .active()
            .and_then(|doc| doc.merge())
            .is_some_and(|tab| tab.perf)
        {
            let line = cx
                .global::<crate::theme_adapter::ThemeAdapter>()
                .scales
                .typography
                .code_md
                .line;
            self.scroll_editor(0., (step * 128) as f32 * line, cx);
        }
    }

    pub fn finish_perf_git(&self) -> Result<(), &'static str> {
        record(|m| {
            let git = m.git.as_mut().ok_or("missing Git measurements")?;
            if git.diff_open_ms.is_none()
                || git.diff_hunk_count < 1000
                || git.diff_split_rows < 50_000
                || git.diff_unified_rows < 50_000
                || git.diff_split_scroll_ms.len() < 300
                || git.diff_unified_scroll_ms.len() < 300
            {
                return Err("insufficient diff rows, hunks or submitted scroll frames");
            }
            if git.merge_chunk_count < 200 || git.merge_scroll_ms.len() < 300 {
                return Err("insufficient merge chunks or submitted scroll frames");
            }
            git.complete = true;
            Ok(())
        })
        .ok_or("measurement disabled")?
    }
}

impl crate::foundation::Foundation {
    pub fn prepare_perf_find_tree(&mut self, cx: &mut gpui::Context<Self>) -> Option<()> {
        use crate::state::line_input::LineInput;
        let session = self.find_window.window.active_mut()?;
        session.header.query = LineInput::default();
        session.header.masks = LineInput {
            buffer: tempest_text::Buffer::new("tests/cases/conformance/**/*.ts"),
            ..LineInput::default()
        };
        self.start_text_find(cx);
        Some(())
    }

    pub fn perf_find_tree_field_ready(&self) -> bool {
        self.find_window_text().is_some() && self.input.line_bounds.is_some()
    }

    pub fn begin_perf_find_tree(&self) -> Option<()> {
        if !self.find_window_focused() {
            return None;
        }
        record(|m| m.search = Some(crate::state::measurement::SearchReadings::begin(now())))
    }

    pub fn perf_find_tree_ready(&self) -> bool {
        record(|m| {
            m.search.as_ref().is_some_and(|search| {
                search.first_result_ms.is_some()
                    && search.search_ms.is_some()
                    && search.tree_rows >= 5000
                    && search.tree_files >= 300
            })
        })
        .unwrap_or(false)
    }

    pub fn start_perf_find_tree_operation(
        &self,
        op: crate::state::measurement::FindTreeOperation,
    ) -> bool {
        let Some(session) = self.find_window.window.active() else {
            return false;
        };
        let rows = session.tree.len();
        let y = self
            .find_window
            .scroll
            .0
            .borrow()
            .base_handle
            .offset()
            .y
            .into();
        record(|m| {
            m.search
                .as_mut()
                .is_some_and(|search| search.start_operation(op, now(), y, rows))
        })
        .unwrap_or(false)
    }

    pub fn finish_perf_find_tree(&self) -> Result<(), &'static str> {
        record(|m| {
            let search = m.search.as_mut().ok_or("missing Find tree measurements")?;
            if search.first_result_ms.is_none()
                || search.search_ms.is_none()
                || search.tree_rows < 5000
                || search.tree_files < 300
                || search.scroll_ms.len() < 50
                || search.expand_all_ms.is_empty()
                || search.collapse_all_ms.is_empty()
            {
                return Err("insufficient results or submitted Find tree frames");
            }
            search.complete = true;
            Ok(())
        })
        .ok_or("measurement disabled")?
    }

    pub fn perf_replace_preview_epoch(&self) -> Option<u64> {
        let session = self.find_window.window.active()?;
        (self.find_window.focus == crate::find_window::Focus::Replace
            && self.find_window.text_query_current()
            && session.can_replace())
        .then_some(session.run.epoch)
    }

    pub fn start_perf_replace_preview_keystroke(&self) -> bool {
        let Some(epoch) = self.perf_replace_preview_epoch() else {
            return false;
        };
        record(|m| {
            m.search
                .as_mut()
                .is_some_and(|search| search.start_replace_preview(epoch, now()))
        })
        .unwrap_or(false)
    }

    pub fn finish_perf_replace_preview(&self) -> Result<(), &'static str> {
        record(|m| {
            let search = m
                .search
                .as_mut()
                .ok_or("missing replacement preview measurements")?;
            if search.tree_rows < 5000 || search.replace_preview_ms.len() < 20 {
                return Err("insufficient matches or submitted replacement preview frames");
            }
            search.complete = true;
            Ok(())
        })
        .ok_or("measurement disabled")?
    }

    pub fn begin_perf_usages(&self) -> Option<()> {
        record(|m| {
            m.search = Some(crate::state::measurement::SearchReadings::begin_usages(
                now(),
            ))
        })
    }

    pub fn perf_usages_finished(&self) -> bool {
        use crate::state::find_results::{Source, Status};
        let Some(tab) = self
            .find_window
            .window
            .active()
            .filter(|tab| matches!(tab.source, Source::Usages(_)))
        else {
            return false;
        };
        matches!(tab.run.status, Status::Failed(_))
            || matches!(&tab.run.status, Status::Done(summary) if summary.matches == 0)
            || record(|m| {
                m.search
                    .as_ref()
                    .is_some_and(|search| search.usages_classify_ms.is_some())
            })
            .unwrap_or(false)
    }

    pub fn finish_perf_usages(&self) -> Result<(), String> {
        use crate::state::{find_results::Status, lsp::LANGUAGE_REQUEST_TIMEOUT};
        let status = &self
            .find_window
            .window
            .active()
            .ok_or("missing Find Usages tab")?
            .run
            .status;
        record(|m| {
            let search = m.search.as_mut().ok_or("missing usages measurements")?;
            if let Status::Failed(error) = status {
                if error == LANGUAGE_REQUEST_TIMEOUT {
                    search.usages_timeout = Some("references request timed out");
                    return Ok(());
                }
                return Err(error.clone());
            }
            if search.usage_count < 100
                || search.usages_response_ms.is_none()
                || search.usages_classify_ms.is_none()
            {
                return Err("perf-usages requires at least 100 usages in a submitted tree".into());
            }
            search.complete = true;
            Ok(())
        })
        .ok_or("measurement disabled")?
    }

    pub fn begin_perf_search_everywhere(&self) -> Option<()> {
        record(|m| {
            m.search = Some(crate::state::measurement::SearchReadings::begin_everywhere(
                now(),
            ));
        })
    }

    pub fn perf_search_everywhere_empty(&self, tab: crate::state::search_everywhere::Tab) -> bool {
        use crate::state::search_everywhere::Tab;
        self.everywhere().is_some_and(|session| {
            let model = &session.model;
            model.tab == tab
                && model.query.is_empty()
                && (tab != Tab::Files
                    || model
                        .files
                        .ready()
                        .is_some_and(|files| !files.index.paths.is_empty()))
        })
    }

    pub fn start_perf_search_everywhere_key(
        &self,
        tab: crate::state::search_everywhere::Tab,
    ) -> bool {
        let Some(session) = self.everywhere() else {
            return false;
        };
        session.model.tab == tab
            && record(|m| {
                m.search.as_mut().is_some_and(|search| {
                    search.start_everywhere_key(
                        self.popup_generation,
                        session.model.generation,
                        tab,
                        now(),
                    )
                })
            })
            .unwrap_or(false)
    }

    pub fn finish_perf_search_everywhere(&self) -> Result<(), &'static str> {
        record(|m| {
            let search = m.search.as_mut().ok_or("missing Search Everywhere measurements")?;
            if search.everywhere_open_ms.is_none() || search.everywhere_index_files == 0
                || search.everywhere_files_ms.len() < 18 || search.everywhere_all_ms.len() < 18
            {
                return Err("Search Everywhere requires a submitted popup, file index and 18 frames per tab");
            }
            search.complete = true;
            Ok(())
        }).ok_or("measurement disabled")?
    }

    pub(crate) fn perf_search_everywhere_paint(
        &self,
        session: &crate::search_everywhere::Session,
    ) -> Option<impl IntoElement + use<>> {
        use crate::state::{
            measurement::EverywherePaint,
            search_everywhere::{SourceState, TEXT_MIN_CHARS, Tab},
        };
        use gpui::Styled as _;
        if !enabled() {
            return None;
        }
        let model = &session.model;
        let index_files = model
            .files
            .ready()
            .map_or(0, |files| files.index.paths.len());
        let settled = match model.tab {
            Tab::Files => index_files > 0,
            Tab::All => {
                index_files > 0
                    && matches!(
                        model.symbols,
                        SourceState::Ready(_) | SourceState::Unavailable(_)
                    )
                    && (model.query.chars().count() < TEXT_MIN_CHARS
                        || matches!(
                            model.text,
                            SourceState::Ready(_) | SourceState::Unavailable(_)
                        ))
            }
            _ => false,
        };
        let paint = EverywherePaint {
            at: 0.,
            popup: self.popup_generation,
            generation: model.generation,
            tab: model.tab,
            index_files,
            settled,
        };
        Some(
            canvas(
                |_, _, _| (),
                move |_, _, _, _| {
                    let at = now();
                    record(|m| {
                        if let Some(search) = &mut m.search {
                            search.everywhere_paint(EverywherePaint { at, ..paint });
                        }
                    });
                },
            )
            .absolute()
            .size_full(),
        )
    }
}

const DEBUG_VARS_OBJECTS: usize = 50;
const DEBUG_VARS_FIELDS: usize = 99;

fn debug_vars_object(index: usize) -> String {
    format!("object{index}")
}

impl crate::foundation::Foundation {
    pub fn begin_perf_debug_vars(
        &mut self,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> Option<()> {
        use crate::state::{debug::VariableRow, dock::ToolWindowId, virtual_tree::Node};

        record(|m| m.debug_vars = Some(Default::default()))?;
        let tree = &mut self.debug.controller.variables;
        tree.set_roots(
            (0..DEBUG_VARS_OBJECTS)
                .map(|object| {
                    let object_name = debug_vars_object(object);
                    Node {
                        part: object_name.clone(),
                        value: VariableRow {
                            name: object_name,
                            value: "{…}".into(),
                            type_name: Some("Object".into()),
                            reference: 1,
                        },
                        expandable: true,
                        children: Some(
                            (0..DEBUG_VARS_FIELDS)
                                .map(|field| {
                                    let name = format!("field{field}");
                                    Node {
                                        part: name.clone(),
                                        value: VariableRow {
                                            name,
                                            value: (object * DEBUG_VARS_FIELDS + field).to_string(),
                                            type_name: Some("number".into()),
                                            reference: 0,
                                        },
                                        expandable: false,
                                        children: None,
                                    }
                                })
                                .collect(),
                        ),
                    }
                })
                .collect(),
        );
        for index in 0..DEBUG_VARS_OBJECTS {
            tree.toggle(&vec![debug_vars_object(index)]);
        }
        if !self.dock.showing(ToolWindowId::Debug) {
            self.toggle_tool_window(ToolWindowId::Debug, window, cx);
        } else {
            cx.notify();
        }
        Some(())
    }

    pub fn scroll_perf_debug_vars(&self, step: usize, cx: &mut gpui::Context<Self>) {
        use crate::state::measurement::DebugVarsReadings;
        let index = (step * 17) % (DebugVarsReadings::ROW_COUNT - DEBUG_VARS_FIELDS);
        self.debug.variables_scroll.scroll_to_item_strict(
            self.debug_variable_list_index(index),
            gpui::ScrollStrategy::Top,
        );
        cx.notify();
    }

    pub fn prepare_perf_debug_vars_expansions(&mut self, cx: &mut gpui::Context<Self>) {
        use crate::state::measurement::DebugVarsReadings;
        for index in 0..DebugVarsReadings::EXPAND_SAMPLES {
            self.debug
                .controller
                .variables
                .toggle(&vec![debug_vars_object(index)]);
        }
        cx.notify();
    }

    pub fn expand_perf_debug_vars(&mut self, index: usize, cx: &mut gpui::Context<Self>) {
        let key = vec![debug_vars_object(index)];
        let tree = &self.debug.controller.variables;
        let rows = tree.rows();
        let row_index = rows
            .iter()
            .position(|row| row.key == key && !row.expanded)
            .expect("collapsed object in Variables");
        let requested = now();
        record(|m| {
            m.debug_vars
                .as_mut()
                .expect("debug variables measurements")
                .expanding = Some((rows.len() + DEBUG_VARS_FIELDS, requested));
        });
        self.debug.variables_scroll.scroll_to_item_strict(
            self.debug_variable_list_index(row_index),
            gpui::ScrollStrategy::Top,
        );
        self.debug.controller.variables.toggle(&key);
        cx.notify();
    }

    pub fn finish_perf_debug_vars(&self) -> Result<(), &'static str> {
        use crate::state::measurement::DebugVarsReadings;
        record(|m| {
            let readings = m
                .debug_vars
                .as_mut()
                .ok_or("missing debug variables measurements")?;
            if readings.row_count < DebugVarsReadings::ROW_COUNT
                || readings.scroll_ms.len() < DebugVarsReadings::SCROLL_SAMPLES
                || readings.expand_ms.len() < DebugVarsReadings::EXPAND_SAMPLES
            {
                return Err("insufficient variables or submitted scroll and expansion frames");
            }
            readings.complete = true;
            Ok(())
        })
        .ok_or("measurement disabled")?
    }
}

const PERF_TESTS_PER_FILE: usize = crate::state::measurement::TestTreeReadings::TEST_COUNT
    / crate::state::measurement::TestTreeReadings::FILE_COUNT;

fn perf_test_name(index: usize) -> String {
    format!("case {index:02}")
}

impl crate::foundation::Foundation {
    pub fn begin_perf_test_tree(
        &mut self,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> Option<()> {
        use crate::state::{dock::ToolWindowId, measurement::TestTreeReadings, test_runs::LastRun};
        use tempest_test::{NodeKind, Scope, TestNode};

        let root = self.project_root.clone()?;
        record(|m| m.test_tree = Some(TestTreeReadings::default()))?;
        self.stop_tests(cx);
        let state = &mut self.tests.state;
        *state = Default::default();
        for file in 0..TestTreeReadings::FILE_COUNT {
            let path = root.join(format!("suite-{file:03}.test.js"));
            state.expect_listing(&path, 0);
            state.set_listed(
                &path,
                0,
                (0..PERF_TESTS_PER_FILE)
                    .map(|index| TestNode {
                        kind: NodeKind::Test,
                        name: Some(perf_test_name(index)),
                        dynamic: false,
                        modifier: None,
                        line: index as u32 + 1,
                        children: Vec::new(),
                    })
                    .collect(),
            );
        }
        let epoch = state.begin(LastRun {
            package_dir: root,
            scope: Scope::All,
            options: Default::default(),
            coverage: false,
        });
        let file_count = state.tree.files.len();
        let test_count = state
            .tree
            .files
            .iter()
            .map(|file| file.children.len())
            .sum();
        record(|m| {
            let readings = m
                .test_tree
                .as_mut()
                .expect("initialized TestTree measurements");
            readings.epoch = epoch;
            readings.file_count = file_count;
            readings.test_count = test_count;
        });
        if !self.dock.showing(ToolWindowId::Tests) {
            self.toggle_tool_window(ToolWindowId::Tests, window, cx);
        } else {
            cx.notify();
        }
        Some(())
    }

    pub fn scroll_perf_test_tree(&self, step: usize, cx: &mut gpui::Context<Self>) {
        use crate::state::measurement::TestTreeReadings;
        let index = (step * 17) % (TestTreeReadings::ROW_COUNT - PERF_TESTS_PER_FILE);
        self.tests_panel
            .scroll
            .scroll_to_item_strict(index, gpui::ScrollStrategy::Top);
        cx.notify();
    }

    pub fn stream_perf_test_tree(&mut self, batch: usize, cx: &mut gpui::Context<Self>) {
        use tempest_test::{Status, TestEvent, TestReport};

        let requested = now();
        let revision = self.tests.state.rows.rebuilds() + 1;
        let Some(epoch) = record(|m| {
            let readings = m.test_tree.as_mut().expect("test tree measurements");
            readings.applying = Some((revision, requested));
            readings.epoch
        }) else {
            return;
        };
        let file = self.tests.state.tree.files[0].path.clone();
        for index in 0..PERF_TESTS_PER_FILE {
            let names = vec![perf_test_name(index)];
            let event = if batch.is_multiple_of(2) {
                TestEvent::Started {
                    file: file.clone(),
                    names,
                }
            } else {
                TestEvent::Finished {
                    file: file.clone(),
                    test: TestReport {
                        names,
                        status: Status::Passed,
                        line: None,
                        duration_ms: Some((batch + index) as u64),
                        failures: Vec::new(),
                        projects: Vec::new(),
                    },
                }
            };
            self.update_test_run(epoch, Ok(event), cx);
        }
    }

    pub fn finish_perf_test_tree(&self) -> Result<(), &'static str> {
        use crate::state::measurement::TestTreeReadings;
        record(|m| {
            let readings = m
                .test_tree
                .as_mut()
                .ok_or("missing test tree measurements")?;
            if readings.file_count < TestTreeReadings::FILE_COUNT
                || readings.test_count < TestTreeReadings::TEST_COUNT
                || readings.row_count < TestTreeReadings::ROW_COUNT
                || readings.scroll_ms.len() < TestTreeReadings::SCROLL_SAMPLES
                || readings.apply_ms.len() < TestTreeReadings::APPLY_SAMPLES
            {
                return Err("insufficient tests, files or submitted scroll and apply samples");
            }
            readings.complete = true;
            Ok(())
        })
        .ok_or("measurement disabled")?
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{Session, TEST_SESSION, record};
    use gpui::{TestAppContext, VisualTestContext};
    use std::{sync::Mutex, time::Instant};
    pub(crate) struct SessionGuard;
    impl SessionGuard {
        pub(crate) fn new() -> Self {
            TEST_SESSION.with(|s| {
                *s.borrow_mut() = Some(Session {
                    start: Instant::now(),
                    state: Mutex::default(),
                    detailed: true,
                    large_untracked: false,
                    test_debug: Mutex::default(),
                })
            });
            Self
        }
    }
    impl Drop for SessionGuard {
        fn drop(&mut self) {
            TEST_SESSION.with(|s| *s.borrow_mut() = None);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn memory_marks_record_the_physical_footprint_for_the_perf_rows() {
        let _session = SessionGuard::new();
        super::memory("closed-tabs");
        let mark = record(|m| serde_json::to_value(&m.memory[0]).unwrap()).unwrap();
        assert_eq!(mark["name"], "closed-tabs");
        // perf.py reads this key for closed_tabs_footprint_over_idle.
        let footprint = mark["footprint_mb"].as_f64().unwrap();
        assert!(footprint > 0., "footprint={footprint}");
        assert!(mark["resident_mb"].as_f64().unwrap() > 0.);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn memory_marks_keep_rss_when_footprint_is_unavailable() {
        let _session = SessionGuard::new();
        super::memory_with_footprint("interactive", || {
            Err(std::io::Error::other("libproc reading unavailable"))
        });
        let mark = record(|m| serde_json::to_value(&m.memory[0]).unwrap()).unwrap();
        assert_eq!(mark["name"], "interactive");
        assert!(mark["resident_mb"].as_f64().unwrap() > 0.);
        assert!(mark["footprint_mb"].is_null());
    }

    #[gpui::test]
    fn debug_vars_workload_scrolls_and_expands_the_painted_variables_list(cx: &mut TestAppContext) {
        use crate::state::measurement::DebugVarsReadings;
        let fixture = crate::run_tests::Fixture::new(cx, true);
        let owner = fixture.view(cx);
        let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
        let _session = SessionGuard::new();
        let mut frame = |update: &mut dyn FnMut(
            &mut crate::foundation::Foundation,
            &mut gpui::Window,
            &mut gpui::Context<crate::foundation::Foundation>,
        )| {
            let started = super::now();
            visual.update(|window, app| owner.update(app, |view, cx| update(view, window, cx)));
            visual.run_until_parked();
            let submitted = super::now();
            record(|m| m.submitted(started, submitted, None, None));
        };
        frame(&mut |view, window, cx| view.begin_perf_debug_vars(window, cx).unwrap());
        assert_eq!(
            record(|m| m.debug_vars.as_ref().unwrap().row_count),
            Some(DebugVarsReadings::ROW_COUNT)
        );
        frame(&mut |view, _, cx| view.scroll_perf_debug_vars(30, cx));
        assert_eq!(
            record(|m| m.debug_vars.as_ref().unwrap().scroll_ms.len()),
            Some(1)
        );
        frame(&mut |view, _, cx| view.prepare_perf_debug_vars_expansions(cx));
        frame(&mut |view, _, cx| view.expand_perf_debug_vars(0, cx));
        assert_eq!(
            record(|m| m.debug_vars.as_ref().unwrap().expand_ms.len()),
            Some(1)
        );
    }

    #[gpui::test]
    fn test_tree_workload_scrolls_and_streams_statuses_into_the_painted_list(
        cx: &mut TestAppContext,
    ) {
        use crate::state::measurement::TestTreeReadings;

        let fixture = crate::run_tests::Fixture::new(cx, true);
        let owner = fixture.view(cx);
        let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
        let _session = SessionGuard::new();
        let mut frame = |update: &mut dyn FnMut(
            &mut crate::foundation::Foundation,
            &mut gpui::Window,
            &mut gpui::Context<crate::foundation::Foundation>,
        )| {
            let started = super::now();
            visual.update(|window, app| owner.update(app, |view, cx| update(view, window, cx)));
            visual.run_until_parked();
            let submitted = super::now();
            record(|m| m.submitted(started, submitted, None, None));
        };
        frame(&mut |view, window, cx| view.begin_perf_test_tree(window, cx).unwrap());
        assert_eq!(
            record(|m| {
                let tree = m.test_tree.as_ref().unwrap();
                (tree.file_count, tree.test_count, tree.row_count)
            }),
            Some((200, 5_000, TestTreeReadings::ROW_COUNT))
        );
        frame(&mut |view, _, cx| view.scroll_perf_test_tree(30, cx));
        assert_eq!(
            record(|m| m.test_tree.as_ref().unwrap().scroll_ms.len()),
            Some(1)
        );
        frame(&mut |view, _, cx| view.stream_perf_test_tree(0, cx));
        assert_eq!(
            record(|m| m.test_tree.as_ref().unwrap().apply_ms.len()),
            Some(1)
        );
        frame(&mut |view, _, cx| view.stream_perf_test_tree(1, cx));
        assert_eq!(
            record(|m| m.test_tree.as_ref().unwrap().apply_ms.len()),
            Some(2)
        );
        owner.read_with(&visual, |view, _| {
            let tree = &view.tests.state;
            assert_eq!(
                tree.tree.files[0].children[0].status,
                tempest_test::Status::Passed
            );
            assert_eq!(tree.tree.files[0].children[0].duration_ms, Some(1));
            assert!(view.finish_perf_test_tree().is_err());
        });
    }

    #[gpui::test]
    fn fold_probes_are_readable_only_under_measurement(cx: &mut TestAppContext) {
        use crate::state::measurement::{clear_fold_work, fold_work};

        struct ClearFoldWork;
        impl Drop for ClearFoldWork {
            fn drop(&mut self) {
                clear_fold_work();
            }
        }

        let (_temp, owner, mut visual) =
            crate::input::tests::setup(cx, b"let n = 1;\nfunction f() {\n    return n;\n}\n");
        assert!(
            owner
                .read_with(&visual, |view, _| view.begin_perf_fold())
                .is_none()
        );
        visual.simulate_keystrokes("alt-cmd-{ x");
        visual.run_until_parked();
        assert!(
            owner
                .read_with(&visual, |view, _| view.perf_fold_probe())
                .is_none()
        );
        assert!(
            fold_work().is_none(),
            "inactive operations must leave counters untouched"
        );
        assert_eq!(
            owner.read_with(&visual, |view, _| view
                .documents
                .active()
                .unwrap()
                .folds
                .len()),
            1
        );

        let _session = SessionGuard::new();
        let _clear = ClearFoldWork;
        assert_eq!(
            owner
                .read_with(&visual, |view, _| view.begin_perf_fold())
                .unwrap()
                .count,
            1
        );
        visual.simulate_keystrokes("alt-cmd-} alt-cmd-{");
        visual.run_until_parked();
        let before = fold_work().unwrap();
        assert!(before.map_builds >= 2);
        let start = super::now();
        visual.simulate_keystrokes("x");
        visual.run_until_parked();
        let after = fold_work().unwrap();
        assert_eq!(after.map_builds, before.map_builds);
        assert!(after.edit_visits > before.edit_visits);
        assert!(super::enabled());
        let revision = owner.read_with(&visual, |view, _| view.perf_fold_probe().unwrap().revision);
        let end = super::now();
        record(|m| {
            assert!(!m.fold_viewport_submitted(revision, start));
            m.submitted(start, end, None, None);
            assert!(m.fold_viewport_submitted(revision, start));
        });
    }
    #[gpui::test]
    fn a_language_phase_caret_key_closes_its_sample_on_the_submitted_frame(
        cx: &mut TestAppContext,
    ) {
        use crate::state::measurement::LanguagePhaseKind;
        let _session = SessionGuard::new();
        let (_temp, owner, mut v) = crate::input::tests::setup(cx, b"ab\ncd\nef\n");
        v.run_until_parked();
        for (phase, index, key) in [
            (LanguagePhaseKind::Signature, 0, "a"),
            (LanguagePhaseKind::Usage, 1, "down"),
            (LanguagePhaseKind::Kept, 2, "right"),
        ] {
            let head = |v: &VisualTestContext| {
                owner.read_with(v, |view, _| {
                    view.documents.active().unwrap().selections.selections[0].head
                })
            };
            let moved_from = head(&v);
            record(|m| m.language_phase = Some(phase));
            let before = super::now();
            v.simulate_keystrokes(key);
            let after = super::now();
            assert_ne!(head(&v), moved_from, "{key} reached the editor");
            record(|m| {
                m.submitted(before, after, None, None);
                assert_eq!(
                    m.language_phases[index].samples.len(),
                    1,
                    "{phase:?} key {key} has no sample after its submitted frame"
                );
            });
        }
    }
    #[gpui::test]
    fn completion_document_samples_follow_the_platform_input_and_frame_path(
        cx: &mut TestAppContext,
    ) {
        let (_temp, _owner, mut visual) = crate::input::tests::setup(cx, b"a");
        let _session = SessionGuard::new();
        record(|m| {
            m.completion_phase = Some(0);
            m.completion_expected = Some((7, 2));
        });
        let before = super::now();
        visual.simulate_keystrokes("d");
        let after = super::now();
        record(|m| {
            assert!(m.completion_phases[0].samples.is_empty());
            m.submitted(before, after, None, None);
            assert_eq!(m.completion_phases[0].samples.len(), 1);
            assert!(m.keystroke_samples.is_empty());
        });
    }
    #[gpui::test]
    fn find_field_edit_records_a_keystroke_sample(cx: &mut TestAppContext) {
        let (_temp, owner, mut v) = crate::input::tests::setup(cx, b"word");
        let _session = SessionGuard::new();
        v.simulate_keystrokes("cmd-f");
        v.simulate_input("q");
        record(|m| {
            assert_eq!(m.staged_inputs().1, 1);
            assert!(m.keystroke_samples.is_empty());
        });
        owner.read_with(&v, |s, _| {
            assert_eq!(s.documents.active().unwrap().version, 0)
        });
    }
    #[gpui::test]
    fn find_field_paint_closes_its_keystroke_sample(cx: &mut TestAppContext) {
        let (_temp, _owner, mut v) = crate::input::tests::setup(cx, b"word");
        let _session = SessionGuard::new();
        v.simulate_keystrokes("cmd-f");
        let before = super::now();
        v.simulate_input("q");
        let after = super::now();
        record(|m| {
            assert_eq!(m.staged_inputs().1, 1);
            m.submitted(before, after, None, None);
            assert_eq!(m.keystroke_samples.len(), 1);
            assert_eq!(m.staged_inputs().1, 0);
        });
    }
    #[test]
    fn normal_measurement_keeps_coarse_cpu_spans_without_per_row_tracing() {
        let _session = SessionGuard::new();
        TEST_SESSION.with(|slot| slot.borrow_mut().as_mut().unwrap().detailed = false);
        drop(super::WorkSpan::new("tree.rows.build"));
        drop(super::WorkSpan::new("tree.label.measure"));
        record(|m| assert!(m.work_profiles.is_empty()));
        drop(super::WorkSpan::new("shell.draw"));
        record(|m| {
            assert_eq!(m.work_profiles.len(), 1);
            assert_eq!(m.work_profiles[0].scope, "shell.draw");
            assert!(m.work_profiles[0].cpu_ms >= 0.);
        });
    }
    #[gpui::test]
    fn prepared_project_is_adopted_without_a_second_listing(cx: &mut TestAppContext) {
        use crate::{foundation::Foundation, theme_adapter, tree::ProjectTree};
        use gpui::AppContext;
        let fixture = tempfile::tempdir().unwrap();
        std::fs::write(fixture.path().join("a.ts"), "export {};").unwrap();
        let _session = SessionGuard::new();
        cx.update(|app| {
            gpui_component::init(app);
            theme_adapter::apply_appearance(gpui::WindowAppearance::Dark, None, app);
        });
        let project = cx.update(|app| app.new(|cx| ProjectTree::new(fixture.path().into(), cx)));
        cx.run_until_parked();
        project.read_with(cx, |tree, _| assert!(tree.state.root_loaded()));
        let window = cx.add_window(|window, cx| {
            let mut shell = Foundation::new(window, cx);
            shell.attach_project(fixture.path().into(), project.clone(), cx);
            shell
        });
        let shell = window.root(cx).unwrap();
        shell.read_with(cx, |shell, app| {
            assert_eq!(shell.project.as_ref(), Some(&project));
            assert!(
                shell.root_loaded(app),
                "prepared rows are available on the initial view"
            );
        });
        cx.run_until_parked();
        record(|m| assert_eq!(m.listings_requested, 1));
    }
    #[gpui::test]
    #[ignore = "headless profiling of the downloaded large fixture"]
    fn profile_tree_scroll_headless(cx: &mut TestAppContext) {
        use crate::{foundation::Foundation, theme_adapter};
        use gpui::{AppContext, VisualTestContext};
        let _session = SessionGuard::new();
        cx.update(|app| {
            let _span = super::WorkSpan::new("startup.components");
            gpui_component::init(app);
        });
        cx.update(|app| {
            theme_adapter::apply_appearance(gpui::WindowAppearance::Dark, None, app);
        });
        let owner = std::rc::Rc::new(std::cell::RefCell::new(None));
        let out = owner.clone();
        let window = cx.add_window(|window, cx| {
            let view = cx.new(|cx| {
                let mut view = Foundation::new(window, cx);
                view.open_project(
                    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("../../fixtures/large/TypeScript"),
                    cx,
                );
                view
            });
            *out.borrow_mut() = Some(view.clone());
            gpui_component::Root::new(view, window, cx)
        });
        let owner = owner.borrow().clone().unwrap();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        for path in ["tests", "tests/baselines", "tests/baselines/reference"] {
            visual.update(|_, app| {
                owner.update(app, |view, cx| {
                    view.expand_tree_path(path, cx);
                })
            });
            visual.run_until_parked();
        }
        for tick in 0..600 {
            visual.update(|_, app| {
                owner.update(app, |view, cx| view.scroll_tree(tick as f32 * 50., cx))
            });
            visual.run_until_parked();
        }
        record(|m| {
            let mut totals = std::collections::BTreeMap::new();
            for p in &m.work_profiles {
                let total = totals.entry(p.scope).or_insert((0, 0., 0.));
                total.0 += 1;
                total.1 += p.wall_ms;
                total.2 += p.cpu_ms;
            }
            eprintln!("headless inclusive spans (calls, wall_ms, cpu_ms): {totals:?}");
            assert_eq!(m.listings.last().unwrap().entries, 46_652);
        });
    }
    #[gpui::test]
    fn twenty_native_edits_are_staged_and_painted_and_arrow_events_are_observed(
        cx: &mut TestAppContext,
    ) {
        let (_temp, owner, mut v) = crate::input::tests::setup(cx, b"");
        let _session = SessionGuard::new();
        v.update(|window, app| {
            super::start(window, app);
            owner.update(app, |_, cx| cx.notify());
        });
        v.run_until_parked();
        for _ in 0..20 {
            v.simulate_keystrokes("a");
            v.update(|_, app| super::collect(app));
        }
        record(|m| {
            assert_eq!(
                m.staged_inputs().1,
                20,
                "all twenty edits must be painted; headless GPUI has no Present event"
            )
        });
        let before = record(|m| m.staged_inputs().0).unwrap();
        for _ in 0..20 {
            v.simulate_keystrokes("left");
            v.update(|_, app| super::collect(app));
        }
        record(|m| {
            assert_eq!(
                m.staged_inputs().0 - before,
                20,
                "raw keyboard observer must be on the focused dispatch path"
            );
            assert_eq!(m.staged_inputs().1, 20, "navigation adds no edit samples");
        });
        super::report();
    }
}

pub(crate) struct LanguagePaint {
    pub completion: Option<CompletionFrame>,
    pub current: Option<crate::state::requests::Current>,
    pub signature: bool,
    pub usages: bool,
    pub hover: bool,
}
type CompletionFrame = (
    crate::state::measurement::CompletionPaint,
    std::rc::Rc<std::cell::Cell<crate::state::tooltip::Rect>>,
    std::rc::Rc<std::cell::Cell<crate::state::tooltip::Rect>>,
    Option<crate::state::measurement::SnippetStamp>,
);
pub(crate) fn language_frame(element: impl IntoElement, frame: LanguagePaint) -> gpui::AnyElement {
    use gpui::Element as _;
    let inner = element.into_any_element();
    if enabled() {
        Profiled {
            inner,
            scopes: ["shell.layout", "shell.prepaint", "shell.paint"],
            frame_scope: Some("shell.draw"),
            language: Some(frame),
        }
        .into_any()
    } else {
        inner
    }
}
pub struct LanguageState {
    pub signature_showing: bool,
    pub requests: u64,
    pub range_count: usize,
    pub answered: bool,
    pub head: usize,
    pub contains_other: bool,
}

pub struct FoldProbe {
    pub revision: crate::state::measurement::FoldRevision,
    pub count: usize,
    pub fresh: bool,
    pub head: usize,
    pub scroll: f32,
    pub scroll_max: f32,
}

pub struct FoldLocation {
    pub start: usize,
    pub scroll: f32,
}

impl crate::foundation::Foundation {
    pub fn begin_perf_fold(&self) -> Option<FoldProbe> {
        let id = self.documents.active()?.id;
        record(|m| {
            m.begin_fold(id);
            crate::state::measurement::enable_fold_work();
        })?;
        self.perf_fold_probe()
    }

    pub fn perf_fold_probe(&self) -> Option<FoldProbe> {
        crate::state::measurement::fold_work()?;
        let doc = self.documents.active()?;
        let viewport = doc.viewport.borrow();
        Some(FoldProbe {
            revision: crate::state::measurement::FoldRevision {
                document: doc.id,
                version: doc.version,
                generation: doc.folds.generation,
            },
            count: doc.folds.len(),
            fresh: doc.syntax.tree(doc.version).is_some(),
            head: doc.selections.selections[0].head,
            scroll: viewport.y,
            scroll_max: (viewport.content_height - viewport.height).max(0.),
        })
    }

    /// The scenario pins physical rows in the frozen fixture, and verifies their contents.
    pub fn perf_fold_location(
        &self,
        row: usize,
        source_prefix: &str,
        clearance: usize,
        cx: &App,
    ) -> Option<FoldLocation> {
        crate::state::measurement::fold_work()?;
        let doc = self.documents.active()?;
        let buffer = doc.buffer.as_ref()?;
        let line = buffer.line(row)?.to_string();
        if !line.starts_with(source_prefix)
            || doc.folds.map().is_hidden(row)
            || (clearance != 0
                && doc.folds.iter().any(|fold| {
                    [fold.start, fold.end]
                        .iter()
                        .any(|&byte| buffer.byte_to_line(byte).abs_diff(row) < clearance)
                }))
        {
            return None;
        }
        let line_height = cx
            .global::<crate::theme_adapter::ThemeAdapter>()
            .scales
            .typography
            .code_md
            .line;
        Some(FoldLocation {
            start: buffer.line_to_byte(row),
            scroll: doc.folds.map().to_display(row) as f32 * line_height,
        })
    }

    pub fn begin_perf_fold_typing(&self) -> Option<()> {
        let probe = self.perf_fold_probe()?;
        let work = crate::state::measurement::fold_work()?;
        record(|m| m.fold_typing(probe.count, work))
    }

    pub fn finish_perf_fold(&self) -> Result<(), &'static str> {
        let probe = self.perf_fold_probe().ok_or("missing fold document")?;
        let work = crate::state::measurement::fold_work().ok_or("missing fold counters")?;
        record(|m| m.finish_fold(probe.count, work)).ok_or("missing fold measurement")?
    }
}
pub enum HoverArrangement {
    Ready,
    Pointer(gpui::Point<gpui::Pixels>),
    Unavailable,
}
pub enum HoverProbe {
    Server,
    Large,
    Pointer(usize),
}
impl crate::foundation::Foundation {
    pub(crate) fn record_language_caret_key(&self) {
        use crate::state::measurement::LanguagePhaseKind;

        // GPUI consumes these bindings before notifying key-down listeners.
        record(|m| {
            if matches!(
                m.language_phase,
                Some(LanguagePhaseKind::Usage | LanguagePhaseKind::Kept)
            ) && let Some(doc) = self.documents.active()
            {
                m.edited(
                    now(),
                    (doc.id, doc.version, self.input.composition_generation),
                );
            }
        });
    }

    pub(crate) fn completion_paint(&self, overlays: bool) -> CompletionFrame {
        let doc = self.documents.active();
        let list = doc.and_then(|doc| doc.completion.showing.as_ref());
        let revision =
            list.and_then(|list| record(|m| m.completion_ranked.get(&list.id).copied()).flatten());
        let documentation =
            self.completion_ui
                .resolved_view
                .as_ref()
                .and_then(|(identity, answer)| {
                    (list.is_some_and(|list| {
                        list.id == identity.list
                            && list
                                .view
                                .get(list.selected)
                                .is_some_and(|row| row.item == identity.index)
                    }) && (answer
                        .detail
                        .as_ref()
                        .is_some_and(|detail| !detail.is_empty())
                        || self
                            .completion_ui
                            .documentation
                            .as_ref()
                            .is_some_and(|document| !document.blocks.is_empty())))
                    .then_some((identity.list, identity.index))
                });
        (
            crate::state::measurement::CompletionPaint {
                target: crate::state::measurement::Target::Document(
                    doc.map_or(0, |doc| doc.id),
                    doc.map_or(0, |doc| doc.version),
                    self.input.composition_generation,
                ),
                list: list.map(|list| list.id),
                revision,
                item_count: list.map_or(0, |list| list.payload.len()),
                visible: overlays && list.is_some_and(|list| !list.view.is_empty()),
                documentation,
            },
            self.completion_ui.bounds.clone(),
            self.completion_ui.documentation_bounds.clone(),
            if SNIPPET_MEASUREMENT.get() == Some(&true) {
                self.perf_snippet_probe().map(|probe| probe.stamp)
            } else {
                None
            },
        )
    }
    pub fn arrange_perf_snippet_seed(
        &mut self,
        caret: usize,
        seed: &str,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        use crate::state::measurement::SNIPPET_CARETS;
        use gpui::EntityInputHandler as _;
        use tempest_text::{Selection, SelectionSet};

        self.focus_editor(window, cx);
        self.select_at(caret, false, false, cx);
        self.replace_text_in_range(None, &"\n".repeat(SNIPPET_CARETS), window, cx);
        let doc = self
            .documents
            .get_mut(self.documents.active.unwrap())
            .unwrap();
        doc.selections = SelectionSet {
            selections: (caret..caret + SNIPPET_CARETS)
                .map(Selection::caret)
                .collect(),
        };
        doc.selections.normalize();
        self.notify_selection_changed(cx);
        self.replace_text_in_range(None, seed, window, cx);
    }

    pub fn selected_completion_snippet_stops(&self, label: &str) -> Option<usize> {
        let doc = self.documents.active()?;
        let list = doc.completion.showing.as_ref()?;
        let row = list.view.get(list.selected)?;
        if list.payload[row.item as usize].label != label {
            return None;
        }
        let crate::state::completion::ResolveState::Resolved(answer) =
            list.resolve.get(&row.item)?
        else {
            return None;
        };
        let (text, is_snippet) = answer.text.as_ref()?;
        if !is_snippet {
            return Some(0);
        }
        let insertion = answer.edit_text.as_deref().unwrap_or(text);
        Some(crate::state::snippet::parse(insertion).stops.len())
    }

    pub fn perf_snippet_probe(&self) -> Option<crate::state::measurement::SnippetProbe> {
        use crate::state::measurement::{SnippetProbe, SnippetStamp};
        let doc = self.documents.active()?;
        let session = doc.snippet.as_ref()?;
        let participants = doc.selections.selections.len();
        if !session.mirror_complete(&doc.selections)
            || !session.stops.iter().all(|stop| stop.len() == participants)
        {
            return None;
        }
        Some(SnippetProbe {
            stamp: SnippetStamp {
                document: doc.id,
                version: doc.version,
                selections: doc.selections.clone(),
            },
            participants,
            stop_count: session.stops.len(),
            stop: session.current,
        })
    }

    pub fn completion_state(&self) -> Option<CompletionState> {
        let doc = self.documents.active()?;
        let list = doc.completion.showing.as_ref()?;
        let resolved = list.view.get(list.selected).is_some_and(|row| {
            matches!(
                list.resolve.get(&row.item),
                Some(crate::state::completion::ResolveState::Resolved(_))
            )
        });
        Some(CompletionState {
            list: list.id,
            revision: list.query_revision,
            item_count: list.payload.len(),
            visible: !list.view.is_empty() && self.completion_ui.bounds.get().width > 0.,
            resolved,
        })
    }
    pub fn language_feature_state(&self, other: usize) -> Option<LanguageState> {
        let doc = self.documents.active()?;
        let head = doc.selections.selections[0].head;
        Some(LanguageState {
            signature_showing: self.signature.showing.is_some(),
            requests: self.usage.requests,
            range_count: doc.usages.ranges.len(),
            answered: doc.usages.answered == doc.version && doc.usages.contains(head),
            head,
            contains_other: doc.usages.contains(other),
        })
    }
}
pub struct CompletionState {
    pub list: u64,
    pub revision: u64,
    pub item_count: usize,
    pub visible: bool,
    pub resolved: bool,
}

#[cfg(test)]
mod language_probe_tests {
    use gpui::TestAppContext;
    #[gpui::test]
    fn pointer_probe_skips_blank_visible_rows(cx: &mut TestAppContext) {
        let (_temp, owner, mut visual) = crate::input::tests::setup(cx, b"\nfoo\n\nbar\n");
        visual.update(|window, cx| {
            owner.update(cx, |view, cx| {
                assert!(matches!(
                    view.arrange_language_hover(super::HoverProbe::Pointer(0), window, cx),
                    super::HoverArrangement::Pointer(_)
                ))
            })
        });
    }
}

#[path = "refactor_perf.rs"]
mod refactor_perf;
pub use refactor_perf::RefactorSampleKind;
pub(crate) use refactor_perf::{RefactorListPaint, refactor_measurement_active};

use crate::state::measurement::ProblemsTreeReadings;

const PERF_PROBLEMS_PER_FILE: usize = 50;

fn publish_perf_problems(doc: &mut crate::state::documents::Document, message: &str) -> f64 {
    use tempest_lsp::{
        diagnostics::{Batch, Diagnostic},
        lifecycle::{Encoding, ServerId},
        sync::{Position, Range},
    };

    let batch = Batch {
        server: ServerId(1),
        uri: format!(
            "file:///{}",
            doc.path.file_name().unwrap().to_string_lossy()
        ),
        version: None,
        diagnostics: (0..PERF_PROBLEMS_PER_FILE)
            .map(|line| Diagnostic {
                range: Range {
                    start: Position {
                        line,
                        character: 20,
                    },
                    end: Position {
                        line,
                        character: 23,
                    },
                },
                severity: Some(1),
                code: Some(2322.into()),
                source: Some("typescript".into()),
                message: message.into(),
                tags: Vec::new(),
                data: None,
            })
            .collect(),
    };
    let answered = now();
    doc.diagnostics.receive(
        batch,
        doc.version,
        doc.version,
        doc.buffer.as_ref().expect("Problems fixture buffer"),
        Encoding::Utf8,
    );
    answered
}

impl crate::foundation::Foundation {
    pub fn begin_perf_problems_tree(
        &mut self,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> Option<()> {
        use crate::state::{dock::ToolWindowId, problems_window::Tab};

        let root = self.project_root.clone()?;
        record(|m| m.problems_tree = Some(ProblemsTreeReadings::default()))?;
        let buffer =
            tempest_text::Buffer::new(&"let value: number = 'x';\n".repeat(PERF_PROBLEMS_PER_FILE));
        for index in 0..ProblemsTreeReadings::FILE_COUNT {
            let path = root.join(format!("perf-problem-{index:03}.ts"));
            let open = self.documents.request_open(path, None)?;
            let doc = self.documents.get_mut(open.id)?;
            doc.buffer = Some(buffer.snapshot());
            publish_perf_problems(doc, "Type 'string' is not assignable to type 'number'.");
        }
        self.problems_window.model.tab = Tab::Project;
        if !self.problems_window_showing() {
            self.toggle_tool_window(ToolWindowId::Problems, window, cx);
        } else {
            cx.notify();
        }
        Some(())
    }

    pub fn scroll_perf_problems_tree(&self, page_down: bool, cx: &mut gpui::Context<Self>) {
        let scroll = &self.problems_window.scroll.0.borrow().base_handle;
        let mut offset = scroll.offset();
        let bottom = -scroll.max_offset().y;
        offset.y = if page_down && offset.y > bottom {
            (offset.y - scroll.bounds().size.height).max(bottom)
        } else {
            Default::default()
        };
        scroll.set_offset(offset);
        cx.notify();
    }

    pub fn update_perf_problems_tree(&mut self, cx: &mut gpui::Context<Self>) -> Option<()> {
        let path = self.project_root.as_ref()?.join("perf-problem-000.ts");
        let doc = self
            .documents
            .tabs
            .iter_mut()
            .find(|doc| doc.path == path)?;
        let revision = self.problems_window.model.tree().rebuilds() + 1;
        let answered =
            publish_perf_problems(doc, "Type 'boolean' is not assignable to type 'number'.");
        record(|m| m.problems_tree.as_mut().unwrap().updating = Some((revision, answered)))?;
        cx.notify();
        Some(())
    }

    pub fn finish_perf_problems_tree(&self) -> Result<(), &'static str> {
        record(|m| {
            let readings = m
                .problems_tree
                .as_mut()
                .ok_or("missing Problems measurements")?;
            if !readings.full_tree_submitted()
                || readings.scroll_ms.len() < ProblemsTreeReadings::SCROLL_SAMPLES
                || readings.update_ms.is_none()
            {
                return Err("insufficient Problems rows, submitted pages or live updates");
            }
            readings.complete = true;
            Ok(())
        })
        .ok_or("measurement disabled")?
    }

    pub(crate) fn measuring_problems_tree(&self) -> bool {
        record(|m| m.problems_tree.is_some()).unwrap_or(false)
    }

    pub(crate) fn perf_problems_tree_paint(&self) -> impl IntoElement + use<> {
        use crate::state::problems_window::Filter;
        use gpui::Styled;

        let model = &self.problems_window.model;
        let tree = model.tree();
        let problem_count = model.counts.get(Filter::Errors);
        let file_count = tree.len().saturating_sub(problem_count);
        let revision = tree.rebuilds();
        let scroll = self.problems_window.scroll.clone();
        canvas(
            |_, _, _| (),
            move |_, _, _, _| {
                let y = f32::from(scroll.0.borrow().base_handle.offset().y);
                let at = now();
                record(|m| {
                    if let Some(readings) = &mut m.problems_tree {
                        readings.painted(y, file_count, problem_count, revision, at);
                    }
                });
            },
        )
        .absolute()
        .size_full()
    }
}

#[cfg(test)]
mod problems_tree_tests {
    use super::{now, record, tests::SessionGuard};
    use gpui::{TestAppContext, VisualTestContext};

    #[gpui::test]
    fn perf_problems_tree_pages_and_publishes_into_the_submitted_list(cx: &mut TestAppContext) {
        use crate::state::problems_window::ProblemNode;

        let fixture = crate::run_tests::Fixture::new(cx, true);
        let owner = fixture.view(cx);
        let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
        let _session = SessionGuard::new();
        let mut frame = |update: &mut dyn FnMut(
            &mut crate::foundation::Foundation,
            &mut gpui::Window,
            &mut gpui::Context<crate::foundation::Foundation>,
        )| {
            let started = now();
            visual.update(|window, app| owner.update(app, |view, cx| update(view, window, cx)));
            visual.run_until_parked();
            record(|m| m.submitted(started, now(), None, None));
        };
        frame(&mut |view, window, cx| view.begin_perf_problems_tree(window, cx).unwrap());
        assert_eq!(
            record(|m| m.problems_tree.as_ref().unwrap().full_tree_submitted()),
            Some(true)
        );
        frame(&mut |view, _, cx| view.scroll_perf_problems_tree(true, cx));
        assert_eq!(
            record(|m| m.problems_tree.as_ref().unwrap().scroll_ms.len()),
            Some(1)
        );
        frame(&mut |view, _, cx| view.update_perf_problems_tree(cx).unwrap());
        owner.read_with(&visual, |view, _| {
            let tree = view.problems_window.model.tree();
            for row in &tree.rows()[1..=super::PERF_PROBLEMS_PER_FILE] {
                let Some(ProblemNode::Problem(problem)) = tree.get(&row.key) else {
                    panic!("expected a replacement diagnostic");
                };
                assert!(problem.diagnostic.message.contains("'boolean'"));
            }
            assert!(view.finish_perf_problems_tree().is_err());
        });
        assert_eq!(
            record(|m| m.problems_tree.as_ref().unwrap().update_ms.is_some()),
            Some(true)
        );
    }
}

pub(crate) fn json_validation_sync(
    document: crate::state::documents::DocumentId,
    version: u64,
    elapsed: Duration,
) {
    record(|m| {
        if let Some(edit) = m
            .json_validate
            .as_mut()
            .and_then(|run| run.pending.as_mut())
            && edit.document == document
            && edit.version == version
        {
            edit.sync_ms = Some(elapsed.as_secs_f64() * 1000.);
        }
    });
}

pub(crate) fn json_validation_landed(
    document: crate::state::documents::DocumentId,
    version: u64,
    elapsed: Duration,
    ingress: Duration,
) {
    record(|m| {
        if let Some(run) = &mut m.json_validate {
            run.landed(
                document,
                version,
                elapsed.as_secs_f64() * 1000.,
                ingress.as_secs_f64() * 1000.,
            );
        }
    });
}

impl crate::foundation::Foundation {
    pub fn perf_json_validation_ready(&self, path: &std::path::Path) -> bool {
        self.documents.active().is_some_and(|doc| {
            doc.path == path
                && self.json_validation_ready(doc.id)
                && doc
                    .diagnostics
                    .entries
                    .iter()
                    .any(|entry| entry.server == crate::state::json::JSON_SERVER)
        })
    }

    pub fn begin_perf_json_validate(&self, large: bool) -> Result<(), &'static str> {
        use crate::state::json::SCHEMA_SIZE_LIMIT;
        let buffer = self
            .documents
            .active()
            .and_then(|doc| doc.buffer.as_ref())
            .ok_or("Missing JSON fixture")?;
        record(|m| {
            let run = m.json_validate.get_or_insert_with(Default::default);
            if large {
                if buffer.len_bytes() <= SCHEMA_SIZE_LIMIT {
                    return Err("The large JSON fixture did not cross the schema size limit");
                }
                run.large_bytes = buffer.len_bytes();
            } else {
                if buffer.line_count() < 5_000 || buffer.len_bytes() > SCHEMA_SIZE_LIMIT {
                    return Err("Expected a 5,000-line JSON fixture below the schema size limit");
                }
                run.lines = buffer.line_count();
            }
            Ok(())
        })
        .ok_or("No performance measurement session")?
    }

    pub fn edit_perf_json_validate(
        &mut self,
        large: bool,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> Result<(), &'static str> {
        use crate::state::measurement::JsonValidateEdit;
        use gpui::EntityInputHandler as _;
        let doc = self.documents.active().ok_or("Missing JSON fixture")?;
        let (document, version) = (doc.id, doc.version.wrapping_add(1));
        record(|m| {
            let run = m
                .json_validate
                .as_mut()
                .ok_or("JSON workload has not started")?;
            if run.pending.is_some() {
                return Err("Previous JSON validation sample is pending");
            }
            run.pending = Some(JsonValidateEdit {
                document,
                version,
                large,
                sync_ms: None,
            });
            Ok(())
        })
        .ok_or("No performance measurement session")??;
        self.select_at(0, false, false, cx);
        self.replace_text_in_range(None, " ", window, cx);
        Ok(())
    }

    pub fn finish_perf_json_validate(&self) -> Result<(), &'static str> {
        use crate::state::measurement::JsonValidateReadings;
        record(|m| {
            let run = m
                .json_validate
                .as_mut()
                .ok_or("JSON workload has not started")?;
            if run.pending.is_some()
                || [false, true]
                    .into_iter()
                    .any(|large| run.samples(large).len() != JsonValidateReadings::EDITS)
            {
                return Err("Incomplete JSON validation samples");
            }
            run.complete = true;
            Ok(())
        })
        .ok_or("No performance measurement session")?
    }
}

impl crate::foundation::Foundation {
    pub fn begin_perf_debug_breakpoints(
        &mut self,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> Option<()> {
        use crate::state::{breakpoints::Lines, measurement::DebugBreakpointsReadings as Readings};

        let root = self
            .canonical_file_operation_root
            .as_ref()
            .or(self.project_root.as_ref())?;
        record(|m| m.debug_breakpoints = Some(Default::default()))?;
        for file in 0..Readings::FILES {
            let mut lines = Lines::default();
            for row in 0..(Readings::BREAKPOINTS / Readings::FILES) {
                lines.toggle(row);
            }
            self.documents
                .breakpoints
                .park(root.join(format!("perf/breakpoints-{file:03}.js")), lines);
        }
        self.show_breakpoints(window, cx);
        cx.notify();
        Some(())
    }

    pub fn scroll_perf_debug_breakpoints(&self, step: usize, cx: &mut gpui::Context<Self>) {
        use crate::state::measurement::DebugBreakpointsReadings;
        let index = (step * 17) % DebugBreakpointsReadings::BREAKPOINTS;
        self.debug
            .breakpoints
            .scroll
            .scroll_to_item_strict(index, gpui::ScrollStrategy::Top);
        cx.notify();
    }

    pub fn toggle_perf_debug_breakpoints(&mut self, cx: &mut gpui::Context<Self>) {
        let list = &mut self.debug.breakpoints;
        let key = vec![crate::state::breakpoints_list::EXCEPTION_GROUP.into()];
        let expand = !list.tree.expanded().contains(&key);
        list.scroll
            .scroll_to_item_strict(0, gpui::ScrollStrategy::Top);
        let requested = now();
        record(|m| {
            m.debug_breakpoints
                .as_mut()
                .unwrap()
                .toggle_requested(expand, requested);
        });
        list.tree.toggle(&key);
        cx.notify();
    }

    pub fn finish_perf_debug_breakpoints(&self) -> Result<(), &'static str> {
        use crate::state::measurement::DebugBreakpointsReadings as Readings;
        record(|m| {
            let readings = m
                .debug_breakpoints
                .as_mut()
                .ok_or("missing Breakpoints list measurements")?;
            if !readings.fixture_rendered()
                || readings.scroll_ms.len() < Readings::SCROLL_SAMPLES
                || readings.toggle_ms.len() < Readings::TOGGLE_SAMPLES
            {
                return Err(
                    "insufficient breakpoints, files or submitted scroll and toggle frames",
                );
            }
            readings.complete = true;
            Ok(())
        })
        .ok_or("measurement disabled")?
    }
}

impl crate::foundation::Foundation {
    pub fn begin_perf_debug_console(
        &mut self,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> Option<()> {
        use crate::state::{
            debug::{DebugReply, LaunchKind, LaunchRequest},
            dock::ToolWindowId,
        };

        let root = self.project_root.clone()?;
        record(|m| m.debug_console = Some(Default::default()))?;
        // Start the controller state without dispatching its adapter launch command.
        self.debug.controller.launch(LaunchRequest {
            name: "Console performance".into(),
            target: LaunchKind::Program(root.join("server.js")),
            cwd: root.clone(),
            root,
            args: Vec::new(),
            breakpoints: Vec::new(),
            exception_filters: Vec::new(),
        });
        self.update_debug(
            crate::debug::Update {
                launch: self.debug.controller.launch_id(),
                payload: crate::debug::Payload::Reply(DebugReply::Started),
            },
            cx,
        );
        self.debug.tab = crate::debug_panel::DebugTab::Console;
        if !self.dock.showing(ToolWindowId::Debug) {
            self.toggle_tool_window(ToolWindowId::Debug, window, cx);
        }
        cx.notify();
        Some(())
    }

    pub fn stream_perf_debug_console(&mut self, batch: usize, cx: &mut gpui::Context<Self>) {
        use crate::{
            debug::{Payload, Update},
            state::{
                debug::{DebugCommand, DebugReply},
                measurement::DebugConsoleReadings,
            },
        };
        use std::fmt::Write as _;
        use tempest_dap::{OutputCategory, SessionEvent, SessionId, protocol::Variable};

        const LINES_PER_BATCH: usize = 50;
        let launch = self.debug.controller.launch_id();
        let output = |category, text, variables_reference| SessionEvent::Output {
            session: SessionId::ROOT,
            category,
            text,
            source: None,
            line: None,
            variables_reference,
        };
        let stdout = |text| Update {
            launch,
            payload: Payload::Event(output(OutputCategory::Stdout, text, 0)),
        };
        let requested = now();
        if batch > 0 && batch.is_multiple_of(4) {
            self.update_debug(stdout(" completed\n".into()), cx);
        }
        let first_line = batch * LINES_PER_BATCH;
        let last_line = first_line + LINES_PER_BATCH - 1;
        let mut text = String::new();
        for line in first_line..last_line {
            if line == 7_450 {
                text.push_str(&"x".repeat(200_000));
                text.push('\n');
            } else {
                writeln!(text, "line {line}").unwrap();
            }
        }
        // Interleave at a text boundary that leaves 10,000 rows after whole-entry eviction.
        let with_object = batch == 0
            || ((batch + 1).is_multiple_of(6) && batch + 1 < DebugConsoleReadings::STREAM_BATCHES);
        if with_object {
            self.update_debug(stdout(std::mem::take(&mut text)), cx);
            let commands =
                self.debug
                    .controller
                    .event(&output(OutputCategory::Console, String::new(), 1));
            let [DebugCommand::ConsoleVariables { entry, .. }] = commands.as_slice() else {
                unreachable!("synthetic console object must request its children");
            };
            let result = [("status", "200"), ("retries", "1"), ("port", "9229")]
                .into_iter()
                .map(|(name, value)| Variable {
                    name: name.into(),
                    value: value.into(),
                    type_name: Some("number".into()),
                    variables_reference: 0,
                })
                .collect();
            self.update_debug(
                Update {
                    launch,
                    payload: Payload::Reply(DebugReply::ConsoleVariables {
                        entry: *entry,
                        result: Ok(result),
                    }),
                },
                cx,
            );
        }
        if batch % 4 == 3 && batch + 1 < DebugConsoleReadings::STREAM_BATCHES {
            write!(text, "line {last_line} partial").unwrap();
        } else {
            writeln!(text, "line {last_line}").unwrap();
        }
        self.update_debug(stdout(text), cx);
        let rebuilds = self.debug.controller.console().index_rebuilds();
        record(|m| {
            let readings = m.debug_console.as_mut().unwrap();
            readings.request_stream(requested);
            readings.object_entries += usize::from(with_object);
            readings.index_rebuilds_streaming = rebuilds;
        });
    }

    pub fn scroll_perf_debug_console(&self, to_bottom: bool, cx: &mut gpui::Context<Self>) {
        let scroll = &self.debug.console_scroll.0.borrow().base_handle;
        let y = if to_bottom {
            -scroll.max_offset().y
        } else {
            gpui::Pixels::ZERO
        };
        assert_ne!(
            scroll.offset().y,
            y,
            "Console scroll step must change position"
        );
        let requested = now();
        record(|m| {
            m.debug_console
                .as_mut()
                .unwrap()
                .request_scroll(y.into(), requested)
        });
        scroll.set_offset(gpui::point(scroll.offset().x, y));
        cx.notify();
    }

    pub fn finish_perf_debug_console(&self) -> Result<(), &'static str> {
        use crate::state::measurement::DebugConsoleReadings as Readings;
        record(|m| {
            let readings = m
                .debug_console
                .as_mut()
                .ok_or("missing Console measurements")?;
            if readings.row_count < 10_000
                || readings.object_entries < 50
                || readings.index_rebuilds_streaming > readings.object_entries
                || readings.stream_ms.len() != Readings::STREAM_BATCHES
                || readings.scroll_ms.len() != Readings::SCROLL_SAMPLES
            {
                return Err("incomplete Console workload");
            }
            readings.complete = true;
            Ok(())
        })
        .ok_or("measurement disabled")?
    }
}

impl crate::foundation::Foundation {
    pub fn begin_perf_agent_chat(
        &mut self,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> Option<()> {
        use crate::state::{dock::ToolWindowId, markdown};
        use tempest_agent::event::{AgentEvent, TurnEnd};

        let mut readings = crate::state::measurement::AgentChatReadings::default();
        readings.render_thread_parses = markdown::AGENT_PARSE_CALLS.get();
        readings.render_thread_highlights = markdown::AGENT_HIGHLIGHT_CALLS.get();
        record(|m| m.agent_chat = Some(readings))?;
        let conversation = &mut self.agent_chat.active.conversation;
        for index in 0..250 {
            assert!(conversation.begin_turn(format!("Review step {}", index + 1), Vec::new()));
            conversation.apply([
                AgentEvent::TextDelta("The check passed.".into()),
                AgentEvent::TurnEnd(TurnEnd::EndTurn),
            ]);
        }
        assert!(conversation.begin_turn("Summarize the implementation".into(), Vec::new()));
        self.start_next_agent_parse(window, cx);
        if !self.dock.showing(ToolWindowId::AgentChat) {
            self.toggle_tool_window(ToolWindowId::AgentChat, window, cx);
        }
        cx.notify();
        Some(())
    }

    pub fn stream_perf_agent_chat(
        &mut self,
        delta: String,
        window: &Window,
        cx: &mut gpui::Context<Self>,
    ) {
        record(|m| m.agent_chat.as_mut().unwrap().request_stream(now()));
        self.apply_agent_chat_events(
            [tempest_agent::event::AgentEvent::TextDelta(delta)],
            window,
            cx,
        );
    }

    pub fn scroll_perf_agent_chat(&self, bottom: bool, cx: &mut gpui::Context<Self>) {
        let rows = &self.agent_chat.active.conversation.rows;
        record(|m| m.agent_chat.as_mut().unwrap().request_scroll(now(), bottom));
        if bottom {
            rows.set_follow_mode(gpui::FollowMode::Tail);
        } else {
            rows.scroll_to(gpui::ListOffset::default());
        }
        cx.notify();
    }

    pub fn finish_perf_agent_chat(&self) -> Result<(), &'static str> {
        use crate::state::{markdown, measurement::AgentChatReadings as Readings};

        record(|m| {
            let readings = m
                .agent_chat
                .as_mut()
                .ok_or("missing Agent Chat measurements")?;
            readings.render_thread_parses =
                markdown::AGENT_PARSE_CALLS.get() - readings.render_thread_parses;
            readings.render_thread_highlights =
                markdown::AGENT_HIGHLIGHT_CALLS.get() - readings.render_thread_highlights;
            if readings.item_count < 500
                || readings.stream_ms.len() != Readings::STREAM_BATCHES
                || readings.scroll_ms.len() != Readings::SCROLL_SAMPLES
                || readings.coloured_tail_samples == 0
            {
                return Err("incomplete Agent Chat workload");
            }
            readings.complete = true;
            Ok(())
        })
        .ok_or("measurement disabled")?
    }
}

pub fn perf_agent_chat_deltas() -> Vec<String> {
    use crate::state::{markdown::INPUT_LIMIT, measurement::AgentChatReadings as Readings};

    let mut reply = String::new();
    let examples = [
        ("rust", "let total = items.iter().count();\n"),
        ("python", "total = sum(item.value for item in items)\n"),
        (
            "typescript",
            "const total = items.map(item => item.value);\n",
        ),
        ("toml", "# Example configuration for a local application\n"),
    ];
    for round in 1..=10 {
        for (language, line) in examples {
            reply.push_str(&format!(
                "## Example {round}\n\n- Review the input\n- Check the output\n\n```{language}\n"
            ));
            reply.push_str(&line.repeat(36));
            reply.push_str("```\n\n");
        }
    }
    let bulk_batches = Readings::STREAM_BATCHES - Readings::FENCE_GROWTH_BATCHES;
    let near_limit = INPUT_LIMIT - 1_400;
    let mut tail = String::from("```rust\n");
    let line = "let output = input.iter().map(|entry| entry.value).collect::<Vec<_>>();\n";
    while tail.len() + line.len() < near_limit {
        tail.push_str(line);
    }
    tail.push_str("//");
    tail.push_str(&"a".repeat(near_limit - tail.len()));

    // Fill the remaining bulk with one fence above the parse cap.
    let bulk_bytes = bulk_batches * 40;
    reply.push_str("```text\n");
    let close = "\n```\n\n";
    let plain_bytes = bulk_bytes - reply.len() - close.len() - tail.len();
    assert!(plain_bytes > INPUT_LIMIT);
    // Short lines keep the plain fallback representative of a real reply.
    let plain_line = "Output from a repeated implementation check completed successfully.\n";
    let plain = plain_line.repeat(plain_bytes.div_ceil(plain_line.len()));
    reply.push_str(&plain[..plain_bytes]);
    reply.push_str(close);
    reply.push_str(&tail);

    let mut deltas = reply
        .as_bytes()
        .chunks(40)
        .map(|bytes| {
            std::str::from_utf8(bytes)
                .expect("ASCII workload")
                .to_owned()
        })
        .collect::<Vec<_>>();
    for batch in 0..Readings::FENCE_GROWTH_BATCHES {
        deltas.push("a".repeat(batch % 5 + 1));
    }
    assert_eq!(deltas.len(), Readings::STREAM_BATCHES);
    deltas
}

pub(crate) fn agent_chat_perf_active() -> bool {
    record(|m| m.agent_chat.is_some()).unwrap_or(false)
}

pub(crate) fn agent_chat_perf_painted(items: usize, bottom: bool, coloured_tail: bool) {
    let painted = now();
    record(|m| {
        if let Some(readings) = &mut m.agent_chat {
            readings.painted(painted, items, bottom, coloured_tail);
        }
    });
}

pub(crate) fn debug_console_perf_paint(
    rows: usize,
    scroll: &gpui::UniformListScrollHandle,
) -> Option<impl IntoElement> {
    use gpui::prelude::*;

    (rows > 0 && record(|m| m.debug_console.is_some()).unwrap_or(false)).then(|| {
        let scroll = scroll.clone();
        canvas(
            |_, _, _| (),
            move |_, _, _, _| {
                let y = scroll.0.borrow().base_handle.offset().y;
                let painted = now();
                record(|m| {
                    if let Some(readings) = &mut m.debug_console {
                        readings.painted(rows, y.into(), painted);
                    }
                });
            },
        )
        .absolute()
        .size_full()
    })
}

#[cfg(test)]
#[gpui::test]
fn debug_console_workload_streams_and_scrolls_the_painted_console(cx: &mut gpui::TestAppContext) {
    use crate::state::{debug_console::RowView, measurement::DebugConsoleReadings as Readings};
    let fixture = crate::run_tests::Fixture::new(cx, true);
    let owner = fixture.view(cx);
    let mut visual = gpui::VisualTestContext::from_window(fixture.window.into(), cx);
    let _session = tests::SessionGuard::new();
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.begin_perf_debug_console(window, cx).unwrap()
        });
    });
    for batch in 0..Readings::STREAM_BATCHES {
        let started = now();
        visual.update(|_, app| {
            owner.update(app, |view, cx| view.stream_perf_debug_console(batch, cx))
        });
        visual.run_until_parked();
        record(|m| m.submitted(started, now(), None, None));
    }
    let (streamed, rows, objects, rebuilds) = record(|m| {
        let readings = m.debug_console.as_ref().unwrap();
        (
            readings.stream_ms.len(),
            readings.row_count,
            readings.object_entries,
            readings.index_rebuilds_streaming,
        )
    })
    .unwrap();
    assert_eq!((streamed, rows, objects), (300, 10_000, 50));
    assert!(
        rebuilds <= objects,
        "{rebuilds} rebuilds for {objects} objects"
    );
    owner.read_with(&visual, |view, _| {
        let console = view.debug.controller.console();
        let RowView::Text { text, .. } = console.row_with_scope(console.widest().unwrap(), |_| true).unwrap() else {
            panic!("the overlong line should still be the widest row");
        };
        assert!(text.ends_with("… (190000 more characters)"), "{text}");
        assert!((0..console.len()).any(|index| {
            matches!(console.row_with_scope(index, |_| true), Some(RowView::Text { text, .. }) if text == "line 9999 partial completed")
        }));
        assert!((0..console.len()).any(|index| {
            matches!(console.row_with_scope(index, |_| true), Some(RowView::Value { key, value: "200", .. }) if key.as_slice() == ["status"])
        }));
    });
    for to_bottom in [false, true] {
        let started = now();
        visual.update(|_, app| {
            owner.update(app, |view, cx| {
                view.scroll_perf_debug_console(to_bottom, cx)
            })
        });
        visual.run_until_parked();
        let edge_row = if to_bottom {
            "debug-console-row-9999"
        } else {
            "debug-console-row-0"
        };
        assert!(visual.debug_bounds(edge_row).is_some(), "{edge_row}");
        record(|m| m.submitted(started, now(), None, None));
    }
    assert_eq!(
        record(|m| m.debug_console.as_ref().unwrap().scroll_ms.len()),
        Some(2)
    );
    owner.read_with(&visual, |view, _| {
        assert!(view.finish_perf_debug_console().is_err())
    });
}

impl crate::foundation::Foundation {
    pub fn begin_perf_debug_attach_picker(
        &mut self,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> Option<()> {
        use crate::{attach_picker::AttachRow, state::measurement::DebugAttachPickerReadings};

        let rows = (0..DebugAttachPickerReadings::PROCESS_ROWS)
            .map(|index| {
                let index = u16::try_from(index).unwrap();
                let port = 10_000 + index;
                let script = if index.is_multiple_of(2) {
                    "worker"
                } else {
                    "api"
                };
                AttachRow::Process {
                    pid: 20_000 + u32::from(index),
                    command: format!("node --inspect={port} apps/{script}-{index:04}.js"),
                    host: "127.0.0.1".into(),
                    port: Some(port),
                }
            })
            .collect();
        let requested = now();
        record(|m| {
            let mut readings = DebugAttachPickerReadings::default();
            readings.request(0, requested);
            m.debug_attach_picker = Some(readings);
        })?;
        self.open_attach_picker_with(Some(rows), window, cx);
        Some(())
    }

    pub fn type_perf_debug_attach_picker(
        &mut self,
        typed: usize,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        use crate::state::measurement::DebugAttachPickerReadings;
        use gpui::EntityInputHandler as _;

        let requested = now();
        record(|m| {
            m.debug_attach_picker
                .as_mut()
                .unwrap()
                .request(typed, requested)
        });
        self.replace_text_in_range(
            None,
            &DebugAttachPickerReadings::FILTER[typed - 1..typed],
            window,
            cx,
        );
    }

    pub fn clear_perf_debug_attach_picker(
        &mut self,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        use crate::state::measurement::DebugAttachPickerReadings;
        use gpui::EntityInputHandler as _;
        self.replace_text_in_range(
            Some(0..DebugAttachPickerReadings::FILTER.len()),
            "",
            window,
            cx,
        );
    }

    pub fn finish_perf_debug_attach_picker(&self) -> Result<(), &'static str> {
        use crate::state::measurement::DebugAttachPickerReadings as Readings;
        record(|m| {
            let readings = m
                .debug_attach_picker
                .as_mut()
                .ok_or("missing attach picker measurements")?;
            if readings.row_count < Readings::PROCESS_ROWS
                || readings.open_ms.is_none()
                || readings.filter_ms.len() != Readings::FILTER_SAMPLES
                || !readings.filter_cleared()
            {
                return Err("incomplete attach picker workload");
            }
            readings.complete = true;
            Ok(())
        })
        .ok_or("measurement disabled")?
    }

    pub(crate) fn attach_picker_perf_paint(&self, index: usize) -> Option<impl IntoElement> {
        use gpui::prelude::*;

        if index != 0
            || !self.attach_picker_live()
            || !record(|m| m.debug_attach_picker.is_some()).unwrap_or(false)
        {
            return None;
        }
        let state = &self.popup.as_ref()?.state;
        let rows = state.items.len().saturating_sub(1);
        let query_len = state.query().len();
        Some(
            canvas(
                |_, _, _| (),
                move |_, _, _, _| {
                    let painted = now();
                    record(|m| {
                        if let Some(readings) = &mut m.debug_attach_picker {
                            readings.painted(rows, query_len, painted);
                        }
                    });
                },
            )
            .absolute()
            .size_full(),
        )
    }
}

#[cfg(test)]
#[gpui::test]
fn debug_attach_picker_workload_opens_and_filters_the_painted_picker(
    cx: &mut gpui::TestAppContext,
) {
    use crate::state::measurement::DebugAttachPickerReadings as Readings;
    let fixture = crate::run_tests::Fixture::new(cx, true);
    let owner = fixture.view(cx);
    let mut visual = gpui::VisualTestContext::from_window(fixture.window.into(), cx);
    let _session = tests::SessionGuard::new();
    let mut frame = |update: &mut dyn FnMut(
        &mut crate::foundation::Foundation,
        &mut Window,
        &mut gpui::Context<crate::foundation::Foundation>,
    )| {
        let started = now();
        visual.update(|window, app| owner.update(app, |view, cx| update(view, window, cx)));
        visual.run_until_parked();
        record(|m| m.submitted(started, now(), None, None));
        owner.read_with(&visual, |view, _| {
            let popup = &view.popup.as_ref().unwrap().state;
            (
                popup.query().to_owned(),
                popup.filtered[0].index,
                popup.filtered.len(),
            )
        })
    };
    frame(&mut |view, window, cx| view.begin_perf_debug_attach_picker(window, cx).unwrap());
    assert_eq!(
        record(|m| {
            let run = m.debug_attach_picker.as_ref().unwrap();
            (run.row_count, run.open_ms.is_some(), run.filter_ms.len())
        }),
        Some((5_000, true, 0))
    );
    for pass in 0..Readings::FILTER_PASSES {
        for typed in 1..=Readings::FILTER.len() {
            let (query, pinned, rows) = frame(&mut |view, window, cx| {
                view.type_perf_debug_attach_picker(typed, window, cx)
            });
            assert_eq!(query, &Readings::FILTER[..typed]);
            assert_eq!((pinned, rows), (0, 2_501));
            assert_eq!(
                record(|m| m.debug_attach_picker.as_ref().unwrap().filter_ms.len()),
                Some(pass * Readings::FILTER.len() + typed)
            );
        }
        let (query, pinned, rows) =
            frame(&mut |view, window, cx| view.clear_perf_debug_attach_picker(window, cx));
        assert!(query.is_empty());
        assert_eq!((pinned, rows), (0, 5_001));
    }
    owner.read_with(&visual, |view, _| {
        view.finish_perf_debug_attach_picker().unwrap()
    });
    assert_eq!(
        record(|m| m.debug_attach_picker.as_ref().unwrap().complete),
        Some(true)
    );
}

#[cfg(test)]
mod structure_nav_ui_tests {
    use super::{now, record, tests::SessionGuard};
    use crate::{foundation::Foundation, run_tests::Fixture};
    use gpui::{Entity, TestAppContext, VisualTestContext};

    #[gpui::test]
    fn structure_nav_workload_paints_after_real_editor_and_filter_keys(cx: &mut TestAppContext) {
        let fixture = crate::run_tests::Fixture::new(cx, false);
        let file = tempfile::Builder::new()
            .suffix(".ts")
            .tempfile_in(&fixture.project)
            .unwrap();
        let owner = fixture.view(cx);
        let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
        let _session = SessionGuard::new();
        let frame = |visual: &mut VisualTestContext,
                     action: &mut dyn FnMut(&mut VisualTestContext)| {
            let started = now();
            action(visual);
            visual.run_until_parked();
            record(|m| m.submitted(started, now(), None, None));
        };

        frame(&mut visual, &mut |visual| {
            visual.update(|window, app| {
                owner.update(app, |view, cx| {
                    view.lsp_environment.path = fixture.project.clone().into_os_string();
                    view.lsp_environment.log = None;
                    if view.trust_dialog_visible() {
                        view.answer_folder_trust(false, cx);
                    }
                    view.begin_perf_structure_nav(file.path(), window, cx)
                        .unwrap();
                })
            });
        });
        for enabled in [false, true] {
            frame(&mut visual, &mut |visual| {
                visual.update(|window, app| {
                    owner.update(app, |view, cx| {
                        view.prepare_perf_structure_typing(enabled, window, cx);
                    })
                });
            });
            owner.read_with(&visual, |view, _| {
                view.type_perf_structure_nav(enabled).unwrap()
            });
            frame(&mut visual, &mut |visual| visual.simulate_keystrokes("x"));
        }
        frame(&mut visual, &mut |visual| {
            visual.update(|_, app| {
                owner.update(app, |view, cx| view.prepare_perf_breadcrumbs(cx));
            })
        });
        owner.read_with(&visual, |view, _| view.move_perf_breadcrumbs().unwrap());
        frame(&mut visual, &mut |visual| {
            visual.simulate_keystrokes("down")
        });
        frame(&mut visual, &mut |visual| {
            visual.update(|_, app| {
                owner.update(app, |view, cx| view.scroll_perf_structure(100, cx));
            })
        });
        frame(&mut visual, &mut |visual| {
            visual.update(|window, app| {
                owner.update(app, |view, cx| view.focus_perf_structure_filter(window, cx));
            })
        });
        owner.read_with(&visual, |view, _| view.filter_perf_structure("9").unwrap());
        frame(&mut visual, &mut |visual| visual.simulate_keystrokes("9"));
        record(|m| {
            let run = m.structure_nav.as_ref().unwrap();
            assert!(run.fixture_rendered());
            assert!(run.apply_ms.is_some());
            assert_eq!(run.baseline_ms.len(), 1);
            assert_eq!(run.typing_ms.len(), 1);
            assert_eq!(run.caret_ms.len(), 1);
            assert_eq!(run.scroll_ms.len(), 1);
            assert_eq!(run.filter_ms.len(), 1);
        })
        .unwrap();
    }

    fn begin_fixture(
        fixture: &Fixture,
        owner: &Entity<Foundation>,
        visual: &mut VisualTestContext,
        path: &std::path::Path,
    ) {
        visual.update(|window, app| {
            owner.update(app, |view, cx| {
                view.lsp_environment.path = fixture.project.clone().into_os_string();
                if view.trust_dialog_visible() {
                    view.answer_folder_trust(false, cx);
                }
                view.begin_perf_structure_nav(path, window, cx).unwrap();
            });
        });
        visual.run_until_parked();
    }

    #[gpui::test]
    fn structure_nav_workload_paints_a_real_call_tree_and_scrolls_it(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx, false);
        let file = tempfile::Builder::new()
            .suffix(".ts")
            .tempfile_in(&fixture.project)
            .unwrap();
        let owner = fixture.view(cx);
        let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
        let _session = SessionGuard::new();
        begin_fixture(&fixture, &owner, &mut visual, file.path());

        let started = now();
        visual.update(|window, app| {
            owner.update(app, |view, cx| {
                view.begin_perf_call_hierarchy(window, cx).unwrap()
            });
        });
        visual.run_until_parked();
        record(|m| {
            m.submitted(started, now(), None, None);
            let run = m.structure_nav.as_ref().unwrap();
            assert_eq!(run.call_hierarchy_count, 5_000);
            assert!(run.call_hierarchy_adopt_ms.is_some());
        });

        let started = now();
        visual.update(|_, app| {
            owner.update(app, |view, cx| view.scroll_perf_call_hierarchy(100, cx));
        });
        visual.run_until_parked();
        record(|m| {
            m.submitted(started, now(), None, None);
            assert_eq!(
                m.structure_nav
                    .as_ref()
                    .unwrap()
                    .call_hierarchy_scroll_ms
                    .len(),
                1
            );
        });
    }

    #[gpui::test]
    fn structure_nav_workload_waits_for_closed_file_snippets_before_measuring_the_popup(
        cx: &mut TestAppContext,
    ) {
        let fixture = Fixture::new(cx, false);
        let file = tempfile::Builder::new()
            .suffix(".ts")
            .tempfile_in(&fixture.project)
            .unwrap();
        let stress = fixture.project.join("stress");
        std::fs::create_dir(&stress).unwrap();
        for index in 0..25 {
            std::fs::write(
                stress.join(format!("entry-{index:05}.ts")),
                "export const value = 1;\n",
            )
            .unwrap();
        }
        let owner = fixture.view(cx);
        let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
        let _session = SessionGuard::new();
        begin_fixture(&fixture, &owner, &mut visual, file.path());

        let (release, gate) = tokio::sync::oneshot::channel();
        crate::recent_locations::READ_GATE.with(|slot| *slot.borrow_mut() = Some(gate));
        let started = now();
        visual.update(|window, app| {
            owner.update(app, |view, cx| {
                view.open_perf_recent_locations(window, cx).unwrap()
            });
        });
        visual.run_until_parked();
        record(|m| {
            m.submitted(started, now(), None, None);
            assert_eq!(
                m.structure_nav.as_ref().unwrap().recent_locations_open_ms,
                None
            );
        });

        let started = now();
        release.send(()).unwrap();
        visual.run_until_parked();
        record(|m| {
            m.submitted(started, now(), None, None);
            let run = m.structure_nav.as_ref().unwrap();
            assert_eq!(run.recent_locations_count, 50);
            assert_eq!(run.recent_locations_disk_count, 25);
            assert!(run.recent_locations_open_ms.is_some());
        });
    }
}

const PERF_STRUCTURE_NAV_EDIT_COLUMN: usize = "function symbol00000() { /* ".len();

impl crate::foundation::Foundation {
    pub fn begin_perf_structure_nav(
        &mut self,
        path: &std::path::Path,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> Result<String, &'static str> {
        use crate::state::{measurement::StructureNavReadings, outline::Outline};

        let mut file = tempest_project::open_file(path)
            .map_err(|_| "the Structure navigation fixture file")?;
        let key = file.disk.key().clone();
        let uri = tempest_lsp::sync::key_to_uri(&key).map_err(|_| "the Structure fixture URI")?;
        let (buffer, data) = perf_structure_nav_fixture();
        file.size_bytes = buffer.len_bytes() as u64;
        file.buffer = buffer;

        let open = self
            .documents
            .request_open(path.to_owned(), None)
            .ok_or("a new Structure navigation fixture tab")?;
        self.documents.complete_open(open.id, Ok(file));
        let doc = self
            .documents
            .get(open.id)
            .ok_or("the Structure fixture document")?;
        let outline = Outline {
            version: doc.version,
            generation: 0,
            data: std::sync::Arc::new(data),
            shifts: Vec::new(),
        };
        record(|m| m.structure_nav = Some(StructureNavReadings::new(open.id)))
            .ok_or("measurement enabled")?;
        self.outline.use_measurement_outline(open.id, key, outline);
        self.prepare_perf_structure_typing(false, window, cx);
        Ok(uri)
    }

    pub fn prepare_perf_structure_typing(
        &mut self,
        enabled: bool,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        use crate::state::dock::ToolWindowId;
        self.settings.breadcrumbs_enabled = enabled;
        self.structure.model.autoscroll = true;
        if self.dock.showing(ToolWindowId::Structure) != enabled {
            self.toggle_tool_window(ToolWindowId::Structure, window, cx);
        }
        let doc = self
            .documents
            .active()
            .expect("the Structure fixture document");
        let buffer = doc.buffer.as_ref().expect("the Structure fixture buffer");
        let line = buffer.line_to_byte(usize::from(enabled));
        self.place_navigation(doc.id, line + PERF_STRUCTURE_NAV_EDIT_COLUMN, cx);
        self.focus_editor(window, cx);
    }

    pub fn prepare_perf_breadcrumbs(&mut self, cx: &mut gpui::Context<Self>) {
        let doc = self.documents.active().expect("the Structure fixture tab");
        let line = doc
            .buffer
            .as_ref()
            .expect("the Structure fixture buffer")
            .line_to_byte(2);
        self.place_navigation(doc.id, line, cx);
    }

    pub fn focus_perf_structure_filter(
        &mut self,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        self.focus_structure_filter(window, cx);
        cx.notify();
    }

    pub fn scroll_perf_structure(&self, step: usize, cx: &mut gpui::Context<Self>) {
        use crate::state::measurement::StructureNavReadings;
        record(|m| {
            if let Some(run) = &mut m.structure_nav {
                run.scrolling = true;
            }
        });
        let index = (step * 17) % StructureNavReadings::SYMBOLS;
        self.structure
            .scroll
            .scroll_to_item_strict(index, gpui::ScrollStrategy::Top);
        cx.notify();
    }

    pub fn filter_perf_structure(&self, query: &str) -> Option<()> {
        use crate::state::measurement::StructureNavInput;
        let at = now();
        record(|m| {
            let run = m.structure_nav.as_mut()?;
            run.scrolling = false;
            run.request(StructureNavInput::Filter(query.into()), at);
            Some(())
        })
        .flatten()
    }

    pub fn type_perf_structure_nav(&self, enabled: bool) -> Option<()> {
        use crate::state::measurement::StructureNavInput;
        let doc = self.documents.active()?;
        let head = doc.selections.selections[0].head + 1;
        let at = now();
        record(|m| {
            m.structure_nav.as_mut()?.request(
                StructureNavInput::Typing {
                    version: doc.version + 1,
                    head,
                    enabled,
                },
                at,
            );
            Some(())
        })
        .flatten()
    }

    pub fn move_perf_breadcrumbs(&self) -> Option<()> {
        use crate::state::measurement::StructureNavInput;
        let doc = self.documents.active()?;
        let buffer = doc.buffer.as_ref()?;
        let line = buffer.byte_to_line(doc.selections.selections[0].head) + 1;
        let head = buffer.line_to_byte(line);
        let at = now();
        record(|m| {
            m.structure_nav.as_mut()?.request(
                StructureNavInput::Caret {
                    version: doc.version,
                    head,
                },
                at,
            );
            Some(())
        })
        .flatten()
    }

    pub fn finish_perf_structure_nav(&self) -> Result<(), &'static str> {
        record(|m| {
            m.structure_nav
                .as_mut()
                .ok_or("Structure navigation measurements")?
                .finish()
        })
        .ok_or("measurement enabled")?
    }

    pub(crate) fn perf_structure_nav_paint(
        &self,
        document: u64,
        query: &str,
        rows: usize,
    ) -> impl IntoElement + use<> {
        use gpui::Styled;
        let scroll = self.structure.scroll.clone();
        let query = query.to_owned();
        let focused = self.structure_filter_focused();
        canvas(
            |_, _, _| (),
            move |_, _, _, _| {
                let y = f32::from(scroll.0.borrow().base_handle.offset().y);
                let at = now();
                record(|m| {
                    if let Some(run) = &mut m.structure_nav {
                        run.structure_painted(document, &query, rows, y, focused, at);
                    }
                });
            },
        )
        .absolute()
        .size_full()
    }
}

fn perf_structure_nav_fixture() -> (tempest_text::Buffer, crate::state::outline::OutlineData) {
    use crate::state::{lsp::SymbolNode, measurement::StructureNavReadings, outline::OutlineData};
    use std::fmt::Write as _;

    let mut text = String::new();
    let mut nodes = Vec::with_capacity(StructureNavReadings::SYMBOLS);
    for index in 0..StructureNavReadings::SYMBOLS {
        let name = format!("symbol{index:05}");
        let start = text.len();
        let selection = start + "function ".len();
        writeln!(text, "function {name}() {{ /*  */ return 0; }}").unwrap();
        nodes.push(SymbolNode {
            selection: selection..selection + name.len(),
            name,
            detail: None,
            kind: 12,
            deprecated: false,
            range: start..text.len() - 1,
            depth: 0,
        });
    }
    (
        tempest_text::Buffer::new(&text),
        OutlineData::new(nodes, false),
    )
}

pub fn structure_nav_requested_symbols(
    log: impl std::io::BufRead,
    uri: &str,
) -> std::io::Result<bool> {
    for line in log.lines() {
        let line = line?;
        let record: serde_json::Value = serde_json::from_str(&line)?;
        if record["direction"] == "Sent"
            && record["message"]["method"] == "textDocument/documentSymbol"
            && record["message"]["params"]["textDocument"]["uri"] == uri
        {
            return Ok(true);
        }
    }
    Ok(false)
}

impl crate::foundation::Foundation {
    pub fn begin_perf_call_hierarchy(
        &mut self,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> Result<(), &'static str> {
        use crate::state::{
            call_hierarchy::{Mode, Session},
            dock::ToolWindowId,
            lsp::{Call, CallItem},
            measurement::StructureNavReadings,
        };
        use tempest_lsp::{
            lifecycle::Encoding,
            sync::{Position, Range},
        };

        let key = self
            .documents
            .active()
            .and_then(|doc| doc.key())
            .ok_or("the call hierarchy fixture document")?;
        let raw = std::sync::Arc::new(serde_json::Value::Null);
        let item = |line| {
            let selection = Range {
                start: Position { line, character: 9 },
                end: Position {
                    line,
                    character: 20,
                },
            };
            CallItem {
                name: format!("symbol{line:05}"),
                detail: None,
                kind: 12,
                deprecated: false,
                key: key.clone(),
                range: selection,
                selection,
                raw: raw.clone(),
            }
        };
        let root = item(0);
        let calls = (1..=StructureNavReadings::CALLERS)
            .map(|line| {
                let item = item(line);
                Call {
                    from_ranges: vec![item.selection],
                    item,
                }
            })
            .collect();
        let generation = self.call_hierarchy.begin_measurement();
        let mut session = Session::new(vec![root], Encoding::Utf16, generation);
        let (root, _) = session
            .set_mode(Mode::Callers)
            .pop()
            .ok_or("the expanded call hierarchy root")?;
        self.show_tool_window(ToolWindowId::CallHierarchy, window, cx);
        record(|m| {
            m.structure_nav
                .as_mut()
                .map(|run| run.begin_call_hierarchy(generation, now()))
        })
        .flatten()
        .ok_or("Structure navigation measurements")?;
        session.loaded(Mode::Callers, &root, calls, false);
        self.call_hierarchy.session = Some(session);
        cx.notify();
        Ok(())
    }

    pub fn scroll_perf_call_hierarchy(&self, step: usize, cx: &mut gpui::Context<Self>) {
        use crate::state::measurement::StructureNavReadings;
        record(|m| {
            if let Some(run) = &mut m.structure_nav {
                run.call_hierarchy_scrolling = true;
            }
        });
        let index = 1 + (step * 17) % StructureNavReadings::CALLERS;
        self.call_hierarchy
            .scroll
            .scroll_to_item_strict(index, gpui::ScrollStrategy::Top);
        cx.notify();
    }

    pub(crate) fn perf_call_hierarchy_paint(
        &self,
        generation: u64,
        rows: usize,
    ) -> impl IntoElement + use<> {
        use gpui::Styled;
        let scroll = self.call_hierarchy.scroll.clone();
        canvas(
            |_, _, _| (),
            move |_, _, _, _| {
                let y = f32::from(scroll.0.borrow().base_handle.offset().y);
                record(|m| {
                    if let Some(run) = &mut m.structure_nav {
                        run.call_hierarchy_painted(generation, rows, y, now());
                    }
                });
            },
        )
        .absolute()
        .size_full()
    }

    pub fn open_perf_recent_locations(
        &mut self,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> Result<(), &'static str> {
        use crate::state::{measurement::StructureNavReadings as Readings, navigation::Location};
        use tempest_project::DocumentKey;

        if self.recent_locations().is_some() {
            return Err("a closed Recent Locations popup before measurement");
        }
        let root = self
            .canonical_file_operation_root
            .as_ref()
            .ok_or("the recent locations fixture root")?;
        let doc = self
            .documents
            .active()
            .ok_or("the active recent locations fixture document")?;
        let buffer = doc
            .buffer
            .as_ref()
            .ok_or("the open recent locations fixture buffer")?;
        let active =
            Location::active(&self.documents).ok_or("the recent locations fixture caret")?;
        let mut history = crate::state::navigation::History::default();
        for index in 0..Readings::RECENT_FROM_DISK {
            let path = root.join(format!("stress/entry-{index:05}.ts"));
            let key = DocumentKey::new(path).map_err(|_| "the closed stress fixture file")?;
            history.record_visit(Location { key, byte: 0 });
        }
        // Spacing the edits more than five lines apart keeps each anchor distinct.
        for index in 0..(Readings::RECENT_LOCATIONS - Readings::RECENT_FROM_DISK) {
            let location = Location {
                key: active.key.clone(),
                byte: buffer.line_to_byte(index * 6),
            };
            history.record_edit(location, buffer);
        }
        self.history = history;
        let at = now();
        self.open_recent_locations(window, cx);
        if self.recent_locations().is_none() {
            return Err("the opened Recent Locations popup");
        }
        let session = self.recent_locations.as_mut().unwrap();
        if session.entries.len() != Readings::RECENT_LOCATIONS
            || session.measure_disk_loads() != Readings::RECENT_FROM_DISK
        {
            return Err("50 recent locations with 25 closed-file snippets");
        }
        record(|m| {
            m.structure_nav
                .as_mut()
                .map(|run| run.begin_recent_locations(self.popup_generation, at))
        })
        .flatten()
        .ok_or("Structure navigation measurements")
    }

    pub(crate) fn perf_recent_locations_paint(
        &self,
        generation: u64,
        rows: usize,
        disk: usize,
    ) -> impl IntoElement + use<> {
        use gpui::Styled;
        canvas(
            |_, _, _| (),
            move |_, _, _, _| {
                record(|m| {
                    if let Some(run) = &mut m.structure_nav {
                        run.recent_locations_painted(generation, rows, disk, now());
                    }
                });
            },
        )
        .absolute()
        .size_full()
    }
}

pub(crate) fn history_list_paint(
    count: usize,
    scroll: gpui::UniformListScrollHandle,
) -> impl IntoElement {
    use gpui::Styled as _;

    canvas(
        |_, _, _| (),
        move |_, _, _, _| {
            let y = f32::from(scroll.0.borrow().base_handle.offset().y);
            let at = now();
            record(|m| {
                if let Some(history) = &mut m.history {
                    history.painted(count, y, at);
                }
            });
        },
    )
    .absolute()
    .size_full()
}

impl crate::foundation::Foundation {
    pub fn begin_perf_history(&mut self, cx: &mut gpui::Context<Self>) -> Option<()> {
        use crate::state::{
            git_view::DiffRows,
            local_history::{HistoryTab, Scope, file_rows},
            measurement::HistoryReadings as Readings,
            recent_changes,
        };
        use tempest_history::{Event, EventKind, FileRevision, Revision};

        let root = self.canonical_file_operation_root.as_ref()?;
        let file = std::path::PathBuf::from("perf-history.ts");
        let mut tab = HistoryTab::new(Scope::File(file.clone()), root.join(&file));
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_millis() as u64;
        let revisions: Vec<_> = (1..=Readings::REVISIONS as u64)
            .map(|id| FileRevision {
                revision: Revision {
                    id,
                    saved_at_ms: now_ms.saturating_sub(id * 61_000),
                    len: 26,
                },
                path: file.clone(),
                object: format!("{id:064x}"),
                kind: Some(EventKind::Save),
                label: None,
                group: Some(id),
            })
            .collect();
        let mut rebuild_ms = Vec::with_capacity(Readings::OPERATION_SAMPLES);
        for _ in 0..Readings::OPERATION_SAMPLES {
            let started = Instant::now();
            let rows = file_rows(&revisions, &[]);
            rebuild_ms.push(started.elapsed().as_secs_f64() * 1000.);
            tab.rows = rows;
        }
        tab.diff.content = Some(DiffRows::build(
            b"export const version = 1;\n",
            b"export const version = 2;\n",
        ));

        let events: Vec<_> = (0..Readings::EVENTS)
            .map(|index| Event {
                id: 0,
                at_ms: now_ms.saturating_sub(index as u64),
                kind: EventKind::External,
                group: index as u64 + 1,
                label: None,
                path: Some(
                    format!(
                        "batch-{:02}/file-{index:05}.ts",
                        index % Readings::OPERATION_SAMPLES
                    )
                    .into(),
                ),
                from: None,
                index: None,
                object: None,
                len: 0,
            })
            .collect();
        let rows = recent_changes::rows(&events);
        let mut filter_ms = Vec::with_capacity(Readings::OPERATION_SAMPLES);
        for sample in 0..Readings::OPERATION_SAMPLES {
            let query = format!("batch-{sample:02}/");
            let started = Instant::now();
            let matches: Vec<_> = recent_changes::matching(&rows, &query).collect();
            filter_ms.push(started.elapsed().as_secs_f64() * 1000.);
            assert_eq!(
                matches.len(),
                Readings::EVENTS / Readings::OPERATION_SAMPLES
            );
        }
        record(|m| {
            let readings = m.history.insert(Readings::default());
            readings.rebuild_ms = rebuild_ms;
            readings.filter_ms = filter_ms;
            readings.event_count = events.len();
        })?;
        self.open_perf_history(tab, cx);
        Some(())
    }

    pub fn scroll_perf_history(&self, step: usize, cx: &mut gpui::Context<Self>) -> Option<()> {
        use crate::state::measurement::HistoryReadings as Readings;

        // Cycle through the list without relying on the viewport height.
        let index = (step * 137) % Readings::REVISIONS;
        self.diff_ui(self.documents.active?)?
            .history
            .scroll
            .scroll_to_item_strict(index, gpui::ScrollStrategy::Top);
        cx.notify();
        Some(())
    }

    pub fn measure_perf_history_external(
        &self,
        fixture: &HistoryPerfFixture,
    ) -> Option<futures::channel::oneshot::Receiver<Result<(), String>>> {
        use crate::state::measurement::HistoryReadings as Readings;

        let mut samples = Vec::with_capacity(Readings::OPERATION_SAMPLES);
        for _ in 0..Readings::OPERATION_SAMPLES {
            let recorder = fixture.recorder.clone();
            let changes = fixture.changes.clone();
            let started = Instant::now();
            self.record_watcher_history(recorder, changes);
            samples.push(started.elapsed().as_secs_f64() * 1000.);
        }
        record(|m| {
            let readings = m.history.as_mut().unwrap();
            readings.external_change_count = fixture.changes.len();
            readings.external_ui_ms = samples;
        })?;
        let (sender, receiver) = futures::channel::oneshot::channel();
        fixture.recorder.run_external(move |history, _| {
            let result = history
                .events()
                .map_err(|error| error.to_string())
                .and_then(|events| {
                    let count = Readings::EXTERNAL_CHANGES * Readings::OPERATION_SAMPLES;
                    (events.len() == count).then_some(()).ok_or_else(|| {
                        format!("expected {count} watcher events, got {}", events.len())
                    })
                });
            let _ = sender.send(result);
        });
        Some(receiver)
    }

    pub fn finish_perf_history(&self) -> Result<(), &'static str> {
        record(|m| {
            m.history
                .as_mut()
                .ok_or("missing History measurements")?
                .finish()
        })
        .ok_or("measurement disabled")?
    }
}

/// The disk-backed phases use isolated roots so the pinned project stays read-only.
pub struct HistoryPerfFixture {
    scratch: std::path::PathBuf,
    recorder: crate::local_history::Recorder,
    changes: std::sync::Arc<[tempest_project::ProjectChange]>,
}

impl HistoryPerfFixture {
    pub fn prepare(scratch: std::path::PathBuf) -> Result<Self, String> {
        use crate::{local_history::Recorder, state::measurement::HistoryReadings as Readings};
        use std::fs;
        use tempest_history::ProjectHistory;
        use tempest_project::{ChangeKind, ProjectChange};

        let prepare = || -> Result<Self, Box<dyn std::error::Error>> {
            let root = scratch.join("watcher");
            fs::create_dir(&root)?;
            let mut changes = Vec::with_capacity(Readings::EXTERNAL_CHANGES);
            for index in 0..Readings::EXTERNAL_CHANGES {
                let path = std::path::PathBuf::from(format!("file-{index:05}.ts"));
                fs::write(root.join(&path), b"export const changed = true;\n")?;
                changes.push(ProjectChange {
                    path,
                    kind: ChangeKind::Changed,
                });
            }
            let history =
                ProjectHistory::open(&scratch.join("watcher-support"), &root, Default::default())?;
            Ok(Self {
                scratch,
                recorder: Recorder::new(history),
                changes: changes.into(),
            })
        };
        prepare().map_err(|error| error.to_string())
    }

    pub fn snapshot_vcs(self) -> Result<(), String> {
        use crate::{local_history::Recorder, state::measurement::HistoryReadings as Readings};
        use std::fs;
        use tempest_git::{Repository, discover, fixture::git};
        use tempest_history::{EventKind, ProjectHistory};
        use tempest_project::TrustStore;

        let snapshot = || -> Result<(), Box<dyn std::error::Error>> {
            let root = self.scratch.join("vcs");
            let support = self.scratch.join("vcs-support");
            fs::create_dir(&root)?;
            git(&root, &["init", "-b", "main"])?;
            git(&root, &["config", "core.excludesFile", "/dev/null"])?;
            git(&root, &["config", "core.fsmonitor", "false"])?;
            for index in 0..Readings::VCS_FILES {
                fs::write(
                    root.join(format!("file-{index:04}.ts")),
                    format!("export const version = {index};\n"),
                )?;
            }
            let mut trust = TrustStore::load(&support);
            trust.trust(&root)?;
            let found = discover(&root).ok_or("missing VCS fixture repository")?;
            let path = std::env::var_os("PATH").unwrap_or_default();
            let repo = Repository::open(found, &root, &trust, &path)?;
            let history = ProjectHistory::open(&support, &root, Default::default())?;
            let recorder = Recorder::new(history);

            let started = Instant::now();
            crate::local_history_vcs::snapshot(&repo, &recorder, "Before Checkout")?;
            let vcs_ms = started.elapsed().as_secs_f64() * 1000.;
            let events = recorder.history().events()?;
            let (omitted, stored) = events.split_last().ok_or("empty VCS snapshot")?;
            if stored.len() != 500
                || stored
                    .iter()
                    .any(|event| event.kind != EventKind::Vcs || event.id == 0)
                || omitted.kind != EventKind::Label
                || omitted.label.as_deref() != Some("Before Checkout (500 files not stored)")
            {
                return Err("incomplete capped VCS snapshot".into());
            }
            record(|m| {
                let readings = m.history.as_mut().unwrap();
                readings.vcs_file_count = Readings::VCS_FILES;
                readings.vcs_ms = Some(vcs_ms);
            })
            .ok_or("measurement disabled")?;
            Ok(())
        };
        snapshot().map_err(|error| error.to_string())
    }
}

/// Use the same isolated trust and per-project dock files that a normal launch reads.
pub fn seed_large_untracked(
    directory: &std::path::Path,
    root: &std::path::Path,
) -> std::io::Result<()> {
    let root = root.canonicalize()?;
    tempest_project::TrustStore::load(directory).trust(&root)?;
    let layouts = directory.join("layout/v1");
    std::fs::create_dir_all(&layouts)?;
    let layout = serde_json::json!({
        "version": 1,
        "root": root,
        "docks": { "bottom": { "visible": true, "active": "commit" } },
    });
    std::fs::write(
        layouts.join(format!("{}.json", tempest_project::path_key(&root))),
        layout.to_string(),
    )
}

impl crate::foundation::Foundation {
    pub fn open_perf_large_untracked(&mut self, cx: &mut gpui::Context<Self>) {
        let root = self
            .project_root
            .as_ref()
            .expect("large untracked fixture root");
        self.open_document(root.join("plans/README.md"), cx);
    }

    pub fn perf_large_untracked_commit_visible(&self) -> bool {
        self.dock.showing(crate::state::dock::ToolWindowId::Commit)
    }

    pub fn refresh_perf_large_untracked(&self) -> bool {
        if self.git.session.is_none() {
            return false;
        }
        self.request_git_status();
        true
    }

    pub fn finish_perf_large_untracked(&self) -> bool {
        let Some(count) = self.adopted_untracked_count() else {
            return false;
        };
        if !self.perf_large_untracked_commit_visible() {
            return false;
        }
        record(|m| m.large_untracked.as_mut().unwrap().untracked_count = Some(count)).is_some()
    }
}

const POWER_SAVE_CALL: &str = "consume(123);\n";
const POWER_SAVE_MARKED_ROWS: usize = 128;
const POWER_SAVE_SERVER: tempest_lsp::lifecycle::ServerId = tempest_lsp::lifecycle::ServerId(1);

impl crate::foundation::Foundation {
    pub fn begin_perf_power_save(
        &mut self,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> Option<()> {
        use crate::state::{
            analysis::SYNTAX_SERVER,
            diagnostics::{Diagnostic, Severity},
            lsp::InlayHint,
            measurement::PowerSaveReadings,
        };
        use tempest_lsp::{
            capabilities::ServerCapabilities,
            highlight, inlay_hints,
            lifecycle::{Connection, Encoding},
            rpc::Router,
        };

        self.set_power_save(false, cx);
        self.settings.inlay_enabled = true;
        self.settings.inlay_parameter_names = true;
        self.settings.usage_highlight = true;
        self.settings.eslint_enabled = false;
        self.settings.project_errors = false;

        // Keep the normal usage painter enabled with a closed in-memory
        // transport. The generated document has no disk identity or server session.
        let router = {
            let runtime = tokio::runtime::Builder::new_current_thread().build().ok()?;
            let _entered = runtime.enter();
            Router::start(tokio::io::empty(), tokio::io::sink(), None).0
        };
        self.lsp_status.connection = Some(Connection {
            router,
            encoding: Encoding::Utf8,
            capabilities: std::sync::Arc::new(ServerCapabilities {
                document_highlight: true,
                ..Default::default()
            }),
            generation: 1,
            process_id: 0,
        });

        let file = self.project_root.as_ref()?.join("perf-power-save.ts");
        let id = self.documents.request_open(file, None)?.id;
        let mut text = POWER_SAVE_CALL.repeat(20_000);
        text.push_str("const invalid = ;\n");
        let doc = self.documents.get_mut(id)?;
        doc.buffer = Some(tempest_text::Buffer::new(&text));
        doc.typescript_published = Some(1);
        self.sync_analysis(cx);

        let doc = self.documents.get_mut(id)?;
        let rows = || (0..POWER_SAVE_MARKED_ROWS).map(|row| row * POWER_SAVE_CALL.len());
        doc.inlay_hints.replace(
            0..text.len(),
            rows()
                .map(|start| InlayHint {
                    byte: start + "consume(".len(),
                    label: "value:".into(),
                    kind: inlay_hints::Kind::Parameter,
                    padding_left: false,
                    padding_right: true,
                })
                .collect(),
        );
        doc.usages.replace(
            rows()
                .map(|start| (start..start + "consume".len(), highlight::Kind::Read))
                .collect(),
        );
        let server = POWER_SAVE_SERVER;
        let version = doc.version;
        let visible = rows()
            .map(|start| {
                Diagnostic::local(
                    server,
                    start..start + "consume".len(),
                    Severity::Error,
                    "typescript",
                    None,
                    "Cannot find name 'consume'.".into(),
                )
            })
            .collect();
        doc.diagnostic_store(server)
            .receive_local(server, visible, version, version);
        let syntax_byte = text.len() - 2;
        let syntax = Diagnostic::local(
            SYNTAX_SERVER,
            syntax_byte..syntax_byte + 1,
            Severity::Error,
            "syntax",
            None,
            "Unexpected `;`".into(),
        );
        doc.diagnostic_store(SYNTAX_SERVER).receive_local(
            SYNTAX_SERVER,
            vec![syntax],
            version,
            version,
        );

        let scans_started = self.status_items.ports.scans_started();
        record(|m| m.power_save = Some(PowerSaveReadings::new(id, now(), scans_started)))?;
        self.start_perf_port_scan(cx)?;
        self.place_navigation(id, "consume".len(), cx);
        self.focus_editor(window, cx);
        Some(())
    }

    pub fn start_perf_power_save_on(&mut self, cx: &mut gpui::Context<Self>) -> Option<()> {
        let scans_started = self.status_items.ports.scans_started();
        record(|m| m.power_save.as_mut()?.start_on(now(), scans_started)).flatten()?;
        self.set_power_save(true, cx);
        self.trigger_perf_port_scan(cx);
        // The seeded hints have no live request owner. Remove them at the
        // same phase boundary at which Power Save retires live hints.
        self.disable_inlay_hints_for_driver();
        Some(())
    }

    pub fn perf_power_save_ready(&self, on: bool) -> bool {
        self.power_save() == on
            && self.active_syntax_ready()
            && self.documents.active().is_some_and(|doc| {
                let (typescript, other) = if on {
                    (&doc.held, &doc.diagnostics)
                } else {
                    (&doc.diagnostics, &doc.held)
                };
                typescript
                    .entries
                    .iter()
                    .any(|row| row.server == POWER_SAVE_SERVER)
                    && !other
                        .entries
                        .iter()
                        .any(|row| row.server == POWER_SAVE_SERVER)
                    && doc.inlay_hints.snapshot().is_empty() == on
                    && doc.usages.ranges.is_empty() == on
            })
            && record(|m| {
                m.power_save
                    .as_ref()
                    .is_some_and(|readings| readings.ready() && readings.ports_scan_ms.is_some())
            }) == Some(true)
    }

    pub fn type_perf_power_save(&self) -> Option<()> {
        let doc = self.documents.active()?;
        record(|m| {
            m.power_save
                .as_mut()?
                .request_key(doc.id, doc.version + 1, now())
        })
        .flatten()
    }

    pub fn finish_perf_power_save(&self) -> Option<()> {
        let scans_started = self.status_items.ports.scans_started();
        record(|m| m.power_save.as_mut()?.finish(scans_started)).flatten()?;
        self.status_items.ports.signal_perf_listener();
        Some(())
    }
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn power_save_workload_samples_typing_with_both_settings(cx: &mut gpui::TestAppContext) {
    use crate::{refactor_test_support::Workbench, state::measurement::PowerSaveReadings};

    cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    let _session = tests::SessionGuard::new();
    let submit = |work: &mut Workbench| {
        work.visual.update(|window, app| {
            let started = now();
            window.refresh();
            window.draw(app).clear(app);
            record(|m| m.submitted(started, now(), None, None));
        });
        work.settle();
    };
    work.update(|view, window, cx| {
        window.activate_window();
        view.begin_perf_power_save(window, cx).unwrap();
    });
    submit(&mut work);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !work.read(|view, _| view.perf_power_save_ready(false)) {
        assert!(Instant::now() < deadline, "port fixture never became ready");
        work.visual
            .executor()
            .advance_clock(Duration::from_millis(30));
        std::thread::sleep(Duration::from_millis(10));
        submit(&mut work);
    }

    for on in [false, true] {
        if on {
            work.update(|view, _, cx| view.start_perf_power_save_on(cx).unwrap());
            submit(&mut work);
        }
        assert!(work.read(|view, _| view.perf_power_save_ready(on)));
        for index in 0..PowerSaveReadings::KEY_SAMPLES {
            work.read(|view, _| view.type_perf_power_save().unwrap());
            work.keys(if index % 2 == 0 { "9" } else { "backspace" });
            submit(&mut work);
            assert_eq!(
                record(|m| m.power_save.as_ref().unwrap().sample_count()),
                Some(index + 1)
            );
        }
    }
    work.read(|view, _| view.finish_perf_power_save().unwrap());
    record(|m| {
        let readings = m.power_save.as_ref().unwrap();
        assert!(readings.ports_scan_ms.unwrap().is_finite());
        assert!(readings.off_port_scans >= 1);
        assert_eq!(readings.on_port_scans, 0);
    })
    .unwrap();
}

impl crate::foundation::Foundation {
    pub fn perf_git_log_repo_ready(&self) -> bool {
        matches!(self.git.state.repo, crate::state::git::Repo::Ready(_))
    }

    pub fn open_perf_git_log(
        &mut self,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> Result<f64, String> {
        let (rss_before, _) = resident_mb()?;
        let opened_at = now();
        record(|m| m.git_log = Some(crate::state::measurement::GitLogReadings::new(opened_at)))
            .ok_or("measurement disabled")?;
        self.show_git_tab(crate::state::git_window::Tab::Log, window, cx);
        Ok(rss_before)
    }

    pub fn scroll_perf_git_log(&self, row: usize, cx: &mut gpui::Context<Self>) {
        self.git
            .log
            .scroll
            .scroll_to_item_strict(row, gpui::ScrollStrategy::Top);
        cx.notify();
    }

    pub fn finish_perf_git_log(&self, rss_before: f64) -> Result<(), String> {
        let (rss_after, _) = resident_mb()?;
        record(|m| {
            m.git_log
                .as_mut()
                .ok_or("Git Log measurements")?
                .finish(rss_after - rss_before)
        })
        .ok_or("measurement disabled")??;
        Ok(())
    }

    pub(crate) fn perf_git_log_paint(&self, rows: usize) -> Option<impl IntoElement + use<>> {
        use gpui::Styled;

        record(|m| m.git_log.is_some()).filter(|active| *active)?;
        let scroll = self.git.log.scroll.clone();
        Some(
            canvas(
                |_, _, _| (),
                move |_, _, _, _| {
                    let y = f32::from(scroll.0.borrow().base_handle.offset().y);
                    let at = now();
                    record(|m| {
                        if let Some(run) = &mut m.git_log {
                            run.painted(rows, y, at);
                        }
                    });
                },
            )
            .absolute()
            .size_full(),
        )
    }
}

#[derive(Default, serde::Serialize)]
struct TestDebugMeasurements {
    #[serde(skip_serializing_if = "Option::is_none")]
    inline_values: Option<InlineValuesReadings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    coverage: Option<CoverageReadings>,
    #[serde(skip)]
    pending: Option<(TestDebugSample, f64, f64)>,
}

#[derive(Default, serde::Serialize)]
struct InlineValuesReadings {
    complete: bool,
    variable_count: usize,
    step_ms: Vec<f64>,
    scroll_ms: Vec<f64>,
}

#[derive(Default, serde::Serialize)]
struct CoverageReadings {
    complete: bool,
    file_count: usize,
    folder_count: usize,
    apply_ms: Vec<f64>,
    tree_scroll_ms: Vec<f64>,
    gutter_scroll_ms: Vec<f64>,
}

#[derive(Clone, Copy)]
pub enum TestDebugSample {
    InlineStep,
    InlineScroll,
    CoverageApply,
    CoverageTreeScroll,
    CoverageGutterScroll,
}

impl TestDebugSample {
    pub fn count(self) -> usize {
        match self {
            Self::InlineStep => 100,
            Self::CoverageApply => 20,
            _ => 300,
        }
    }

    fn samples(self, data: &mut TestDebugMeasurements) -> Option<&mut Vec<f64>> {
        match self {
            Self::InlineStep => Some(&mut data.inline_values.as_mut()?.step_ms),
            Self::InlineScroll => Some(&mut data.inline_values.as_mut()?.scroll_ms),
            Self::CoverageApply => Some(&mut data.coverage.as_mut()?.apply_ms),
            Self::CoverageTreeScroll => Some(&mut data.coverage.as_mut()?.tree_scroll_ms),
            Self::CoverageGutterScroll => Some(&mut data.coverage.as_mut()?.gutter_scroll_ms),
        }
    }

    pub fn recorded(self) -> usize {
        with_test_debug_measurements(|data| self.samples(data).map_or(0, |samples| samples.len()))
            .unwrap_or(0)
    }

    fn request(self, started: f64) {
        let ready = now();
        with_test_debug_measurements(|data| data.pending = Some((self, started, ready)));
    }
}

fn with_test_debug_measurements<R>(f: impl FnOnce(&mut TestDebugMeasurements) -> R) -> Option<R> {
    with_session(|session| f(&mut session.test_debug.lock().unwrap()))
}

fn test_debug_submitted(draw_started: f64, submitted: f64) {
    with_test_debug_measurements(|data| {
        let Some((sample, started, ready)) = data.pending else {
            return;
        };
        if draw_started < ready || submitted < draw_started {
            return;
        }
        data.pending = None;
        if let Some(samples) = sample.samples(data) {
            let from = match sample {
                TestDebugSample::InlineStep | TestDebugSample::CoverageApply => started,
                _ => draw_started,
            };
            samples.push(submitted - from);
        }
    });
}

#[derive(serde::Serialize)]
struct MeasurementReport<'a> {
    #[serde(flatten)]
    measurement: &'a Measurement,
    #[serde(flatten)]
    test_debug: &'a TestDebugMeasurements,
}

const PERF_INLINE_VARIABLES: usize = 200;
const PERF_INLINE_LINES: u32 = 400;
const PERF_COVERAGE_FOLDERS: usize = 1_000;
const PERF_COVERAGE_FILES: usize = 20_000;

pub fn perf_test_debug_source(inline: bool) -> String {
    use std::fmt::Write as _;

    if !inline {
        return "consume(123);\n".repeat(PERF_COVERAGE_FILES);
    }
    let mut source = String::from("function calculate() {\n");
    for index in 0..PERF_INLINE_VARIABLES {
        writeln!(source, "  let value{index} = {index};").unwrap();
    }
    for index in 0..PERF_INLINE_LINES as usize - PERF_INLINE_VARIABLES - 2 {
        writeln!(source, "  value{index} += 1;").unwrap();
    }
    source.push_str("}\n");
    source
}

pub fn perf_coverage_result(
    path: &std::path::Path,
    cycle: usize,
) -> crate::state::coverage::CoverageResult {
    use tempest_test::{Coverage, FileCoverage, LineHits};

    let root = path.parent().expect("coverage fixture root");
    let files = (0..PERF_COVERAGE_FOLDERS).flat_map(|folder| {
        (0..PERF_COVERAGE_FILES / PERF_COVERAGE_FOLDERS).map(move |file| FileCoverage {
            path: root.join(format!("group-{folder:04}/module-{file:02}.js")),
            lines: vec![LineHits {
                line: 1,
                hits: ((file + cycle) % 3) as u64,
            }],
            branches: Vec::new(),
        })
    });
    crate::state::coverage::CoverageResult::collect(
        root,
        Coverage {
            complete: true,
            files: files
                .take(PERF_COVERAGE_FILES - 1)
                .chain(std::iter::once(FileCoverage {
                    path: path.to_owned(),
                    lines: (1..=PERF_COVERAGE_FILES as u32)
                        .map(|line| LineHits {
                            line,
                            hits: u64::from(line % 3),
                        })
                        .collect(),
                    branches: Vec::new(),
                }))
                .collect(),
        },
    )
}

impl crate::foundation::Foundation {
    pub fn begin_perf_test_debug(
        &mut self,
        path: std::path::PathBuf,
        inline: bool,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        use crate::state::{
            debug::{LaunchKind, LaunchRequest},
            dock::ToolWindowId,
        };

        // The generated buffer and reports have a path for editor identity and
        // freshness checks, while the workloads need no external language service.
        self.set_power_save(true, cx);
        self.focus_editor(window, cx);
        self.open_document(path.clone(), cx);
        with_test_debug_measurements(|data| {
            if inline {
                data.inline_values = Some(InlineValuesReadings::default());
            } else {
                data.coverage = Some(CoverageReadings::default());
            }
        });
        if inline {
            self.settings.debugger_inline_values = true;
            let root = path.parent().expect("inline fixture root").to_owned();
            self.debug.controller.launch(LaunchRequest {
                name: "Inline values workload".into(),
                root: root.clone(),
                target: LaunchKind::Program(path),
                args: Vec::new(),
                cwd: root,
                breakpoints: Vec::new(),
                exception_filters: Vec::new(),
            });
            self.update_debug(
                crate::debug::Update {
                    launch: self.debug.controller.launch_id(),
                    payload: crate::debug::Payload::Reply(crate::state::debug::DebugReply::Started),
                },
                cx,
            );
        } else {
            self.show_tool_window(ToolWindowId::Coverage, window, cx);
        }
    }

    pub fn perf_test_debug_ready(&self) -> bool {
        self.documents
            .active()
            .is_some_and(|doc| doc.buffer.is_some())
            && self.active_syntax_ready()
    }

    pub fn step_perf_inline_values(
        &mut self,
        cycle: usize,
        cx: &mut gpui::Context<Self>,
    ) -> Option<()> {
        use crate::{
            debug::{Payload, Update},
            state::debug::DebugReply,
        };
        use tempest_dap::{
            SessionEvent, SessionId,
            protocol::{Scope, Source, StackFrame, Thread, Variable},
        };

        let path = self
            .documents
            .active()?
            .key()?
            .path()
            .to_string_lossy()
            .into_owned();
        let launch = self.debug.controller.launch_id();
        let mut inject =
            |view: &mut Self, payload| view.update_debug(Update { launch, payload }, cx);
        let started = now();
        inject(
            self,
            Payload::Event(SessionEvent::Stopped {
                session: SessionId::ROOT,
                thread_id: Some(1),
                reason: "step".into(),
                description: None,
                hit_breakpoint_ids: Vec::new(),
                all_threads_stopped: true,
            }),
        );
        let controller = &self.debug.controller;
        let ticket = controller.ticket(controller.selected_session()?);
        for reply in [
            DebugReply::Threads {
                ticket,
                result: Ok(vec![Thread {
                    id: 1,
                    name: "Main".into(),
                }]),
            },
            DebugReply::Frames {
                ticket,
                thread: 1,
                result: Ok(vec![StackFrame {
                    id: 1,
                    name: "calculate".into(),
                    source: Some(Source {
                        name: None,
                        path: Some(path),
                    }),
                    line: PERF_INLINE_LINES - 1 - (cycle % 2) as u32,
                    column: 3,
                }]),
            },
            DebugReply::InlineScopes {
                ticket,
                frame: 1,
                result: Ok(vec![Scope {
                    name: "Local".into(),
                    variables_reference: 2,
                    expensive: false,
                }]),
            },
            DebugReply::InlineVariables {
                ticket,
                scope: 0,
                result: Ok((0..PERF_INLINE_VARIABLES)
                    .map(|index| Variable {
                        name: format!("value{index}"),
                        value: (index + cycle).to_string(),
                        type_name: None,
                        variables_reference: 0,
                    })
                    .collect()),
            },
        ] {
            inject(self, Payload::Reply(reply));
        }
        self.refresh_inline_value_labels();
        let shown = self.debug.controller.inline_values.shown()?;
        if shown.frame.ticket != ticket || self.debug.inline_labels.is_none() {
            return None;
        }
        with_test_debug_measurements(|data| {
            data.inline_values.as_mut().unwrap().variable_count = shown.values.len();
        });
        TestDebugSample::InlineStep.request(started);
        Some(())
    }

    pub fn apply_perf_coverage(
        &mut self,
        result: crate::state::coverage::CoverageResult,
        cx: &mut gpui::Context<Self>,
    ) -> Option<()> {
        use crate::state::test_runs::LastRun;
        use tempest_test::{RunnerKind, Scope, TestEvent};

        let root = self.project_root.clone()?;
        let epoch = self.tests.state.begin(LastRun {
            package_dir: root,
            scope: Scope::All,
            options: Default::default(),
            coverage: true,
        });
        self.tests.last_runner = Some(RunnerKind::Jest);
        let started = now();
        self.tests.state.receive_coverage(epoch, result);
        self.update_test_run(
            epoch,
            Ok(TestEvent::Completed {
                report: None,
                code: Some(0),
                signal: None,
            }),
            cx,
        );
        let coverage = &self.tests.state.coverage;
        with_test_debug_measurements(|data| {
            let readings = data.coverage.as_mut().unwrap();
            readings.file_count = coverage.files.len();
            readings.folder_count = coverage.folders.folders.len();
        });
        TestDebugSample::CoverageApply.request(started);
        Some(())
    }

    pub fn expand_perf_coverage_tree(&self, cx: &mut gpui::Context<Self>) {
        let coverage = &self.tests.state.coverage;
        self.coverage_window.sync(coverage);
        for name in coverage.folders.folders.keys() {
            self.coverage_window.toggle(&vec![name.clone()], coverage);
        }
        cx.notify();
    }

    pub fn show_perf_coverage_gutter(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) {
        let side = self
            .dock
            .side_of(crate::state::dock::ToolWindowId::Coverage);
        self.hide_dock_side(side, window, cx);
        self.focus_editor(window, cx);
    }

    pub fn perf_coverage_gutter_ready(&self) -> bool {
        self.documents
            .active()
            .and_then(|doc| self.coverage_marks(doc))
            .is_some_and(|entry| entry.lines_total >= PERF_COVERAGE_FILES)
    }

    pub fn scroll_perf_test_debug(
        &mut self,
        sample: TestDebugSample,
        step: usize,
        cx: &mut gpui::Context<Self>,
    ) {
        match sample {
            TestDebugSample::InlineScroll => self.scroll_editor(0., (step % 300) as f32 * 16., cx),
            TestDebugSample::CoverageTreeScroll => {
                self.coverage_window
                    .scroll
                    .scroll_to_item_strict(step * 61, gpui::ScrollStrategy::Top);
                cx.notify();
            }
            TestDebugSample::CoverageGutterScroll => {
                self.scroll_editor(0., (step * 701) as f32, cx)
            }
            _ => unreachable!("scroll sample expected"),
        }
        sample.request(0.);
    }

    pub fn finish_perf_test_debug(&self, inline: bool) -> Result<(), &'static str> {
        use TestDebugSample::*;

        let kinds: &[TestDebugSample] = if inline {
            &[InlineStep, InlineScroll]
        } else {
            &[CoverageApply, CoverageTreeScroll, CoverageGutterScroll]
        };
        if kinds
            .iter()
            .any(|sample| sample.recorded() < sample.count())
        {
            return Err("insufficient submitted test and debug samples");
        }
        with_test_debug_measurements(|data| {
            if inline {
                let readings = data
                    .inline_values
                    .as_mut()
                    .ok_or("missing inline values readings")?;
                if readings.variable_count < PERF_INLINE_VARIABLES {
                    return Err("insufficient inline variables");
                }
                readings.complete = true;
            } else {
                let readings = data.coverage.as_mut().ok_or("missing coverage readings")?;
                if readings.file_count < PERF_COVERAGE_FILES
                    || readings.folder_count < PERF_COVERAGE_FOLDERS
                {
                    return Err("insufficient coverage files or folders");
                }
                readings.complete = true;
            }
            Ok(())
        })
        .ok_or("measurement disabled")?
    }
}

#[cfg(test)]
mod test_debug_measurement_tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext};
    use std::path::{Path, PathBuf};

    fn start(
        cx: &mut TestAppContext,
        inline: bool,
    ) -> (
        crate::run_tests::Fixture,
        gpui::Entity<crate::foundation::Foundation>,
        VisualTestContext,
        PathBuf,
    ) {
        let fixture = crate::run_tests::Fixture::new(cx, true);
        let owner = fixture.view(cx);
        let path = fixture.project.join("perf-test-debug.js");
        std::fs::write(&path, perf_test_debug_source(inline)).unwrap();
        let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
        visual.update(|window, cx| {
            owner.update(cx, |view, cx| {
                view.begin_perf_test_debug(path.clone(), inline, window, cx)
            });
        });
        visual.run_until_parked();
        assert!(owner.read_with(&visual, |view, _| view.perf_test_debug_ready()));
        (fixture, owner, visual, path)
    }

    fn submit(visual: &mut VisualTestContext) {
        let started = now();
        visual.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
        test_debug_submitted(started, now());
    }

    #[gpui::test]
    fn the_inline_values_workload_records_steps_and_scroll_frames(cx: &mut TestAppContext) {
        let _session = super::tests::SessionGuard::new();
        let (_fixture, owner, mut visual, _) = start(cx, true);
        for cycle in 0..2 {
            owner.update(&mut visual, |view, cx| {
                view.step_perf_inline_values(cycle, cx).unwrap()
            });
            assert_eq!(TestDebugSample::InlineStep.recorded(), cycle);
            submit(&mut visual);
            assert_eq!(TestDebugSample::InlineStep.recorded(), cycle + 1);
        }
        owner.update(&mut visual, |view, cx| {
            view.scroll_perf_test_debug(TestDebugSample::InlineScroll, 1, cx)
        });
        submit(&mut visual);
        assert_eq!(TestDebugSample::InlineScroll.recorded(), 1);
        assert!(owner.read_with(&visual, |view, _| {
            view.finish_perf_test_debug(true).is_err()
        }));
    }

    #[gpui::test]
    fn the_coverage_workload_scrolls_the_tree_and_the_gutter(cx: &mut TestAppContext) {
        let _session = super::tests::SessionGuard::new();
        let (_fixture, owner, mut visual, path) = start(cx, false);
        let path = Path::new(&path).canonicalize().unwrap();
        owner.update(&mut visual, |view, cx| {
            view.apply_perf_coverage(perf_coverage_result(&path, 0), cx)
                .unwrap()
        });
        visual.run_until_parked();
        submit(&mut visual);
        assert_eq!(TestDebugSample::CoverageApply.recorded(), 1);
        owner.update(&mut visual, |view, cx| view.expand_perf_coverage_tree(cx));
        owner.update(&mut visual, |view, cx| {
            view.scroll_perf_test_debug(TestDebugSample::CoverageTreeScroll, 2, cx);
        });
        submit(&mut visual);
        assert_eq!(TestDebugSample::CoverageTreeScroll.recorded(), 1);
        assert!(owner.read_with(&visual, |view, _| {
            let scroll = &view.coverage_window.scroll;
            f32::from(scroll.0.borrow().base_handle.offset().y) < 0.
                && view.perf_coverage_gutter_ready()
        }));
        visual.update(|window, cx| {
            owner.update(cx, |view, cx| {
                view.show_perf_coverage_gutter(window, cx);
                view.scroll_perf_test_debug(TestDebugSample::CoverageGutterScroll, 2, cx);
            });
        });
        submit(&mut visual);
        assert_eq!(TestDebugSample::CoverageGutterScroll.recorded(), 1);
        assert!(owner.read_with(&visual, |view, _| {
            view.documents.active().unwrap().viewport.borrow().y > 0.
                && view.finish_perf_test_debug(false).is_err()
        }));
    }
}

impl crate::foundation::Foundation {
    pub fn begin_perf_todo_tree(
        &mut self,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> Result<(), String> {
        use crate::state::{dock::ToolWindowId, measurement::TodoTreeReadings};

        if self.todo_window.started || self.power_save() {
            return Err("TODO perf requires an unscanned project with Power Save off".into());
        }
        let (rss_before, _) = resident_mb()?;
        let opened_at = now();
        record(|m| m.todo_tree = Some(TodoTreeReadings::new(opened_at, rss_before)))
            .ok_or("measurement disabled")?;
        self.toggle_tool_window(ToolWindowId::Todo, window, cx);
        Ok(())
    }

    pub fn scroll_perf_todo_tree(&self, cx: &mut gpui::Context<Self>) {
        let scroll = &self.todo_window.scroll.0.borrow().base_handle;
        let mut offset = scroll.offset();
        let bottom = -scroll.max_offset().y;
        offset.y = if offset.y > bottom {
            (offset.y - scroll.bounds().size.height).max(bottom)
        } else {
            Default::default()
        };
        scroll.set_offset(offset);
        cx.notify();
    }

    pub fn finish_perf_todo_tree(&self) -> Result<(), String> {
        let (rss_after, _) = resident_mb()?;
        record(|m| {
            m.todo_tree
                .as_mut()
                .ok_or("missing TODO measurements")?
                .finish(rss_after)
        })
        .ok_or("measurement disabled")??;
        Ok(())
    }

    pub(crate) fn perf_todo_tree_paint(&self, rows: usize) -> Option<impl IntoElement + use<>> {
        use gpui::Styled;

        if !self.todo_window.settled() || !record(|m| m.todo_tree.is_some()).unwrap_or(false) {
            return None;
        }
        let scroll = self.todo_window.scroll.clone();
        let file_count = self.todo_window.snapshot.len();
        Some(
            canvas(
                |_, _, _| (),
                move |_, _, _, _| {
                    let y = f32::from(scroll.0.borrow().base_handle.offset().y);
                    let at = now();
                    record(|m| {
                        if let Some(run) = &mut m.todo_tree {
                            run.painted(rows, file_count, y, at);
                        }
                    });
                },
            )
            .absolute()
            .size_full(),
        )
    }
}
