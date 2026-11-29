//! Measure editor-view work through the normal editor and frame submission paths.
use super::{fail, language_wait, require_foreground};
use gpui::{AsyncWindowContext, Entity, Keystroke};
use std::{
    cell::Cell,
    path::PathBuf,
    time::{Duration, Instant},
};
use tempest_ui::{
    actions::{SplitRight, UnsplitAll},
    foundation::Foundation,
    measurement,
    state::measurement::{EditorViewFrame, EditorViewPaint, EditorViewReadings as Readings},
};

const SCENE: &str = "perf-editor-view";
const BLOCK_LINES: usize = 500;
const CHECKER: &str = "src/compiler/checker.ts";
const MINIFIED: &str = "../../fixtures/ts-sample/perf/min.js";

pub(super) fn run_editor_view<'a>(
    view: &'a Entity<Foundation>,
    cx: &'a mut AsyncWindowContext,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'a>> {
    Box::pin(async move {
        measurement::record(|m| m.editor_view = Some(Readings::default()))
            .expect("editor view measurement");
        let fixture = PathBuf::from(std::env::args_os().nth(1).expect("perf fixture root"));
        let checker = open(view, cx, fixture.join(CHECKER)).await;

        cx.update(|_, cx| {
            view.update(cx, |view, cx| view.set_perf_editor_wrap(false, cx));
        })
        .expect("unwrapped checker");
        // Start inside createTypeChecker so the scroll paints both aids.
        let guides = scroll(view, cx, checker, 1495, ScrollPhase::Guides).await;

        cx.update(|window, cx| {
            require_foreground(window);
            view.update(cx, |view, cx| view.set_editor_aids_enabled(false, cx));
            window.dispatch_action(Box::new(SplitRight), cx);
        })
        .expect("split checker");
        let sibling = wait_for(
            view,
            cx,
            |view| {
                view.perf_editor_view_probe()
                    .and_then(|probe| probe.sibling_scroll)
            },
            "two laid-out panes on checker.ts",
        )
        .await;
        let split = scroll(view, cx, checker, 1800, ScrollPhase::Split).await;
        cx.update(|window, cx| {
            require_foreground(window);
            assert_eq!(
                view.read(cx)
                    .perf_editor_view_probe()
                    .unwrap()
                    .sibling_scroll,
                Some(sibling),
                "scrolling one pane moved the other pane"
            );
            window.dispatch_action(Box::new(UnsplitAll), cx);
        })
        .expect("unsplit checker");
        language_wait(
            view,
            cx,
            deadline(),
            |view| {
                view.perf_editor_view_probe()
                    .is_some_and(|probe| probe.sibling_scroll.is_none())
            },
            "one checker.ts pane after Unsplit All",
        )
        .await;

        enable_wrap(view, cx, checker).await;
        let first = position_wrapped_typing(view, cx, checker).await;
        let wrapped_scroll = scroll(view, cx, checker, first, ScrollPhase::Wrap).await;
        position_wrapped_typing(view, cx, checker).await;
        let wrapped_keys = keys(view, cx, checker, 1).await;

        let requested = cx
            .update(|window, cx| {
                require_foreground(window);
                view.update(cx, |view, cx| {
                    view.set_perf_editor_wrap(false, cx);
                    view.prepare_perf_editor_column(BLOCK_LINES, window, cx);
                });
                measurement::now()
            })
            .expect("column block");
        frame(
            view,
            cx,
            checker,
            requested,
            |paint| paint.wrap_width.is_none(),
            "positioned 500-line column block",
        )
        .await;
        let column_keys = keys(view, cx, checker, BLOCK_LINES).await;

        let min = open(
            view,
            cx,
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(MINIFIED),
        )
        .await;
        cx.update(|_, cx| {
            let probe = view
                .read(cx)
                .perf_editor_view_probe()
                .expect("min.js editor");
            assert!(probe.normal, "min.js must open in Normal mode");
        })
        .expect("min.js file mode");
        let before = enable_wrap(view, cx, min).await.paint.wrap_width.unwrap();
        let (requested, wrapped_rows) = cx
            .update(|window, cx| {
                require_foreground(window);
                let probe = view
                    .read(cx)
                    .perf_editor_view_probe()
                    .expect("min.js editor");
                assert!(
                    probe.wrapped_rows > 0,
                    "min.js must have continuation rows before rewrap"
                );
                let mut size = window.viewport_size();
                size.width *= 0.8;
                let requested = measurement::now();
                window.resize(size);
                (requested, probe.wrapped_rows)
            })
            .expect("min.js resize");
        let resized = frame(
            view,
            cx,
            min,
            requested,
            |paint| paint.wrap_width.is_some_and(|width| width < before),
            "submitted min.js wrap map at the narrower text width",
        )
        .await;
        cx.update(|_, cx| {
            measurement::record(|m| {
                let run = m.editor_view.as_mut().unwrap();
                run.wrap_scroll_ms = wrapped_scroll;
                run.wrap_keystroke_ms = wrapped_keys;
                run.wrap_rewrap_ms = Some(resized.submitted - requested);
                run.wrapped_rows = wrapped_rows;
                run.guides_sticky_scroll_ms = guides;
                run.column_block_keystroke_ms = column_keys;
                run.split_scroll_ms = split;
                run.complete = true;
            });
            cx.quit();
        })
        .expect("editor view perf shutdown");
    })
}

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(10)
}

async fn wait_for<T: Copy>(
    view: &Entity<Foundation>,
    cx: &mut AsyncWindowContext,
    read: impl Fn(&Foundation) -> Option<T>,
    waiting: &str,
) -> T {
    let value = Cell::new(None);
    language_wait(
        view,
        cx,
        deadline(),
        |view| {
            value.set(read(view));
            value.get().is_some()
        },
        &format!("{SCENE}: {waiting}"),
    )
    .await;
    value.get().unwrap()
}

async fn open(view: &Entity<Foundation>, cx: &mut AsyncWindowContext, path: PathBuf) -> u64 {
    let path = path.canonicalize().unwrap_or_else(|error| {
        fail(&format!(
            "{SCENE}: could not open {}: {error}",
            path.display()
        ))
    });
    let requested = cx
        .update(|window, cx| {
            require_foreground(window);
            let requested = measurement::now();
            view.update(cx, |view, cx| {
                view.open_document(path.clone(), cx);
                view.focus_editor(window, cx);
            });
            requested
        })
        .expect("editor view fixture window");
    let document = wait_for(
        view,
        cx,
        |view| view.perf_editor_document(&path),
        &format!("loaded {}", path.display()),
    )
    .await;
    frame(
        view,
        cx,
        document,
        requested,
        |_| true,
        "submitted fixture editor",
    )
    .await;
    document
}

async fn frame(
    view: &Entity<Foundation>,
    cx: &mut AsyncWindowContext,
    document: u64,
    requested: f64,
    accepts: impl Fn(EditorViewPaint) -> bool,
    waiting: &str,
) -> EditorViewFrame {
    wait_for(
        view,
        cx,
        |_| {
            measurement::record(|m| {
                m.editor_view
                    .as_ref()
                    .unwrap()
                    .frame_after(requested, |paint| {
                        paint.document == document && accepts(paint)
                    })
            })
            .flatten()
        },
        waiting,
    )
    .await
}

async fn enable_wrap(
    view: &Entity<Foundation>,
    cx: &mut AsyncWindowContext,
    document: u64,
) -> EditorViewFrame {
    let requested = cx
        .update(|_, cx| {
            let requested = measurement::now();
            view.update(cx, |view, cx| {
                view.set_perf_editor_wrap(true, cx);
                cx.notify();
            });
            requested
        })
        .expect("enable editor view soft wrap");
    frame(
        view,
        cx,
        document,
        requested,
        |paint| paint.wrap_width.is_some(),
        "submitted soft wrap",
    )
    .await
}

async fn position_wrapped_typing(
    view: &Entity<Foundation>,
    cx: &mut AsyncWindowContext,
    document: u64,
) -> usize {
    let (requested, row) = cx
        .update(|_, cx| {
            let requested = measurement::now();
            let row = view
                .update(cx, |view, cx| view.prepare_perf_wrapped_typing(cx))
                .unwrap_or_else(|| fail("checker.ts has no wrapped line for typing"));
            (requested, row)
        })
        .expect("wrapped typing position");
    frame(
        view,
        cx,
        document,
        requested,
        |paint| paint.wrap_width.is_some(),
        "positioned wrapped caret",
    )
    .await;
    row
}

#[derive(Clone, Copy)]
enum ScrollPhase {
    Wrap,
    Guides,
    Split,
}

async fn scroll(
    view: &Entity<Foundation>,
    cx: &mut AsyncWindowContext,
    document: u64,
    first: usize,
    phase: ScrollPhase,
) -> Vec<f64> {
    let line_height = cx
        .update(|_, cx| view.read(cx).perf_editor_line_height(cx))
        .expect("editor view line height");
    let mut samples = Vec::with_capacity(Readings::SCROLL_SAMPLES);
    for step in 1..=Readings::SCROLL_SAMPLES {
        let leg = step % 120;
        let offset = (first + leg.min(120 - leg)) as f32 * line_height;
        let requested = cx
            .update(|window, cx| {
                require_foreground(window);
                let requested = measurement::now();
                view.update(cx, |view, cx| view.scroll_editor_by_axis(offset, false, cx));
                requested
            })
            .expect("editor view scroll window");
        let presented = frame(
            view,
            cx,
            document,
            requested,
            |paint| {
                paint.scroll == offset
                    && match phase {
                        ScrollPhase::Wrap => paint.wrap_width.is_some(),
                        ScrollPhase::Guides => paint.guides && paint.sticky,
                        ScrollPhase::Split => paint.wrap_width.is_none(),
                    }
            },
            match phase {
                ScrollPhase::Wrap => "submitted scroll with soft wrap",
                ScrollPhase::Guides => "submitted scroll with guides and sticky headers",
                ScrollPhase::Split => "submitted scroll in the focused split",
            },
        )
        .await;
        samples.push(presented.submitted - presented.draw_start);
    }
    samples
}

async fn keys(
    view: &Entity<Foundation>,
    cx: &mut AsyncWindowContext,
    document: u64,
    carets: usize,
) -> Vec<f64> {
    let mut samples = Vec::with_capacity(Readings::KEY_SAMPLES);
    let column = carets == BLOCK_LINES;
    for _ in 0..Readings::KEY_SAMPLES {
        let (requested, version) = cx
            .update(|window, cx| {
                require_foreground(window);
                let before = view
                    .read(cx)
                    .perf_editor_view_probe()
                    .expect("typing editor");
                let requested = measurement::now();
                window.dispatch_keystroke(Keystroke::parse("x").unwrap(), cx);
                let after = view
                    .read(cx)
                    .perf_editor_view_probe()
                    .expect("edited document");
                assert_eq!(after.document, document);
                assert!(after.version > before.version);
                assert_eq!(
                    after.bytes,
                    before.bytes + carets,
                    "every caret must insert one byte"
                );
                if column {
                    assert_eq!(before.block_carets, carets);
                    assert_eq!(after.block_carets, carets);
                }
                (requested, after.version)
            })
            .expect("editor view typing window");
        let presented = frame(
            view,
            cx,
            document,
            requested,
            |paint| paint.version == version && paint.wrap_width.is_some() != column,
            "submitted editor keystroke",
        )
        .await;
        samples.push(presented.submitted - requested);
    }
    samples
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_view_is_a_dispatched_perf_workload() {
        assert!(std::ptr::fn_addr_eq(
            super::super::in_memory_workload(SCENE).unwrap(),
            run_editor_view as super::super::InMemoryWorkload,
        ));
    }
}
