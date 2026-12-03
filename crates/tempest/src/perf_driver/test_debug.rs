use super::{InMemoryWorkload, fail, language_wait, require_foreground};
use gpui::{AsyncWindowContext, Entity, Window};
use std::time::{Duration, Instant};
use tempest_ui::{
    foundation::Foundation,
    measurement::{self, TestDebugSample},
};

pub(super) fn workload(scene: &str) -> Option<InMemoryWorkload> {
    match scene {
        "perf-inline-values" => Some(run::<true>),
        "perf-coverage" => Some(run::<false>),
        _ => None,
    }
}

fn run<'a, const INLINE: bool>(
    view: &'a Entity<Foundation>,
    cx: &'a mut AsyncWindowContext,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'a>> {
    use TestDebugSample::*;

    Box::pin(async move {
        let directory = tempfile::tempdir().unwrap_or_else(|error| fail(&error.to_string()));
        let file = directory.path().canonicalize().unwrap().join("workload.js");
        std::fs::write(&file, measurement::perf_test_debug_source(INLINE))
            .unwrap_or_else(|error| fail(&error.to_string()));
        cx.update(|window, cx| {
            require_foreground(window);
            view.update(cx, |view, cx| {
                view.begin_perf_test_debug(file.clone(), INLINE, window, cx)
            });
        })
        .expect("test and debug perf window");
        language_wait(
            view,
            cx,
            deadline(),
            Foundation::perf_test_debug_ready,
            "the test and debug fixture buffer",
        )
        .await;
        if INLINE {
            for cycle in 0..InlineStep.count() {
                cx.update(|window, cx| {
                    require_foreground(window);
                    view.update(cx, |view, cx| view.step_perf_inline_values(cycle, cx))
                        .unwrap_or_else(|| fail("inline values were not published"));
                })
                .expect("inline step window");
                wait(view, cx, InlineStep, cycle + 1).await;
            }
            scroll(view, cx, InlineScroll).await;
        } else {
            for cycle in 0..CoverageApply.count() {
                let path = file.clone();
                let result = cx
                    .background_executor()
                    .spawn(async move { measurement::perf_coverage_result(&path, cycle) })
                    .await;
                cx.update(|window, cx| {
                    require_foreground(window);
                    view.update(cx, |view, cx| view.apply_perf_coverage(result, cx))
                        .unwrap_or_else(|| fail("coverage report was not published"));
                })
                .expect("coverage apply window");
                wait(view, cx, CoverageApply, cycle + 1).await;
            }
            cx.update(|_, cx| view.update(cx, |view, cx| view.expand_perf_coverage_tree(cx)))
                .expect("coverage tree window");
            scroll(view, cx, CoverageTreeScroll).await;
            cx.update(|window, cx| {
                view.update(cx, |view, cx| view.show_perf_coverage_gutter(window, cx))
            })
            .expect("coverage gutter window");
            language_wait(
                view,
                cx,
                deadline(),
                Foundation::perf_coverage_gutter_ready,
                "fresh coverage for the open buffer",
            )
            .await;
            scroll(view, cx, CoverageGutterScroll).await;
        }
        cx.update(|_, cx| {
            view.read(cx)
                .finish_perf_test_debug(INLINE)
                .unwrap_or_else(|error| fail(error));
            cx.quit();
        })
        .expect("test and debug perf shutdown");
    })
}

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(20)
}

async fn wait(
    view: &Entity<Foundation>,
    cx: &mut AsyncWindowContext,
    sample: TestDebugSample,
    expected: usize,
) {
    language_wait(
        view,
        cx,
        deadline(),
        |_| sample.recorded() >= expected,
        "submitted test and debug frames",
    )
    .await;
}

async fn scroll(view: &Entity<Foundation>, cx: &mut AsyncWindowContext, sample: TestDebugSample) {
    cx.update(|window, _| scroll_next_frame(window, view.clone(), sample, 1))
        .expect("test and debug scroll window");
    wait(view, cx, sample, sample.count()).await;
}

fn scroll_next_frame(
    window: &mut Window,
    view: Entity<Foundation>,
    sample: TestDebugSample,
    step: usize,
) {
    window.on_next_frame(move |window, cx| {
        require_foreground(window);
        measurement::collect(cx);
        let recorded = sample.recorded();
        if recorded < sample.count() {
            // Do not replace a pending sample if a frame was skipped.
            if recorded + 1 == step {
                view.update(cx, |view, cx| view.scroll_perf_test_debug(sample, step, cx));
                scroll_next_frame(window, view, sample, step + 1);
            } else {
                scroll_next_frame(window, view, sample, step);
            }
            window.refresh();
        }
    });
}

#[test]
fn the_in_memory_driver_routes_perf_inline_values_to_its_workload() {
    let scene = tempest_ui::state::scenes::find("perf-inline-values").unwrap();
    assert!(std::ptr::fn_addr_eq(
        super::in_memory_workload(scene.name).unwrap(),
        run::<true> as InMemoryWorkload
    ));
}

#[test]
fn the_in_memory_driver_routes_perf_coverage_to_its_workload() {
    let scene = tempest_ui::state::scenes::find("perf-coverage").unwrap();
    assert!(std::ptr::fn_addr_eq(
        super::in_memory_workload(scene.name).unwrap(),
        run::<false> as InMemoryWorkload
    ));
}
