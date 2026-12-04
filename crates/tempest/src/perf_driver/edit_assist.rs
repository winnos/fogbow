//! Run edit-assist keys and list scrolling through the live workbench.
use super::{fail, language_wait, require_foreground};
use gpui::{App, AsyncWindowContext, Entity, Keystroke, Window};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tempest_ui::{
    foundation::Foundation,
    measurement,
    state::measurement::{EditAssistReadings as Readings, EditAssistSample as Sample},
};

const SCENE: &str = "perf-edit-assist";
const HUGE: &str = "../../fixtures/ts-sample/perf/huge.js";
const MOVE_SOURCE: &str = "entry-00000.ts";

pub(super) fn run_edit_assist<'a>(
    view: &'a Entity<Foundation>,
    cx: &'a mut AsyncWindowContext,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'a>> {
    Box::pin(async move {
        measurement::record(|m| m.edit_assist = Some(Readings::default()))
            .expect("edit assist measurement");
        let huge = Path::new(env!("CARGO_MANIFEST_DIR")).join(HUGE);
        let stress = PathBuf::from(std::env::args_os().nth(1).expect("perf fixture root"));
        open_editor(view, cx, huge).await;
        word_expansion(view, cx).await;

        open_editor(view, cx, stress.join(MOVE_SOURCE)).await;
        paste_history(view, cx).await;
        move_chooser(view, cx).await;

        cx.update(|_, cx| {
            update_readings(|run| run.finish().unwrap_or_else(|error| fail(error)));
            cx.quit();
        })
        .expect("edit assist shutdown");
    })
}

async fn open_editor(view: &Entity<Foundation>, cx: &mut AsyncWindowContext, path: PathBuf) {
    let path = path.canonicalize().unwrap_or_else(|error| {
        fail(&format!(
            "{SCENE}: could not open {}: {error}",
            path.display()
        ))
    });
    cx.update(|window, cx| {
        require_foreground(window);
        view.update(cx, |view, cx| {
            view.open_document(path.clone(), cx);
            view.focus_editor(window, cx);
        });
    })
    .expect("open edit assist fixture");
    wait(
        view,
        cx,
        |view| view.perf_edit_assist_editor_ready(&path),
        "laid-out fixture editor",
    )
    .await;
}

async fn word_expansion(view: &Entity<Foundation>, cx: &mut AsyncWindowContext) {
    cx.update(|_, cx| view.update(cx, |view, cx| view.prepare_perf_word_expansion(cx)))
        .expect("prepare word expansion candidates");
    for index in 0..Readings::KEY_SAMPLES {
        let mut key = Keystroke::parse("alt-/").unwrap();
        key.key_char = Some("÷".into());
        press(view, cx, Sample::WordExpansion, key, move |view| {
            view.perf_word_expanded(index)
        })
        .await;
    }
    cx.update(|window, cx| {
        require_foreground(window);
        let elapsed = view.update(cx, |view, cx| view.measure_perf_word_exhaustion(cx));
        update_readings(|run| run.word_expansion_exhaust_ms = Some(elapsed));
    })
    .expect("exhausted word expansion");
}

async fn paste_history(view: &Entity<Foundation>, cx: &mut AsyncWindowContext) {
    cx.update(|window, cx| {
        require_foreground(window);
        let (count, bytes) = view.update(cx, |view, cx| view.prepare_perf_history(window, cx));
        update_readings(|run| {
            run.history_entries = count;
            run.history_entry_bytes = bytes;
        });
    })
    .expect("prepare history fixture");
    wait(
        view,
        cx,
        |view| view.perf_history_scroll_offset().is_some(),
        "laid-out history list",
    )
    .await;

    for step in 1..=Readings::SCROLL_SAMPLES {
        let owner = view.clone();
        let (count, before) = cx
            .update(|window, cx| {
                let before = owner.read(cx).perf_history_scroll_offset().unwrap();
                window.on_next_frame(move |window, cx| {
                    require_foreground(window);
                    let requested = measurement::now();
                    owner.update(cx, |view, cx| view.scroll_perf_paste_history(step * 6, cx));
                    update_readings(|run| {
                        run.expect_frame(Sample::HistoryScroll, requested, measurement::now())
                    });
                });
                (sample_count(Sample::HistoryScroll), before)
            })
            .expect("schedule history list scroll");
        wait(
            view,
            cx,
            |view| {
                sample_count(Sample::HistoryScroll) > count
                    && view
                        .perf_history_scroll_offset()
                        .is_some_and(|offset| offset != before)
            },
            "submitted history list scroll",
        )
        .await;
    }

    cx.update(|window, cx| {
        require_foreground(window);
        view.update(cx, |view, cx| view.prepare_perf_history_filter(window, cx));
    })
    .expect("prepare history query");
    wait(
        view,
        cx,
        |view| view.perf_history_filter_ready(true),
        "initial history query",
    )
    .await;
    for index in 0..Readings::KEY_SAMPLES {
        let has_match = index % 2 != 0;
        let key = if has_match { "backspace" } else { "z" };
        let count = sample_count(Sample::HistoryFilter);
        cx.update(|window, _| {
            window.on_next_frame(move |window, cx| {
                require_foreground(window);
                let requested = measurement::now();
                update_readings(|run| run.expect_history_filter(has_match, requested));
                window.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
            });
        })
        .expect("schedule history filter key");
        wait(
            view,
            cx,
            |_| sample_count(Sample::HistoryFilter) > count,
            "submitted history filter key",
        )
        .await;
    }
}

async fn move_chooser(view: &Entity<Foundation>, cx: &mut AsyncWindowContext) {
    cx.update(|window, cx| {
        require_foreground(window);
        view.update(cx, |view, cx| view.open_perf_move_chooser(window, cx));
    })
    .expect("open move chooser");
    wait(
        view,
        cx,
        |view| view.perf_move_chooser_files("").is_some(),
        "indexed move chooser",
    )
    .await;
    let files = cx
        .update(|_, cx| view.read(cx).perf_move_chooser_files("").unwrap())
        .expect("count indexed chooser files");
    if files != Readings::CHOOSER_FILES {
        fail(&format!(
            "{SCENE}: expected {} chooser files, got {files}",
            Readings::CHOOSER_FILES
        ));
    }
    update_readings(|run| run.chooser_files = files);

    cx.update(|window, cx| {
        require_foreground(window);
        window.dispatch_keystroke(Keystroke::parse("e").unwrap(), cx);
    })
    .expect("prepare chooser query");
    wait(
        view,
        cx,
        |view| view.perf_move_chooser_files("e").is_some(),
        "initial chooser query",
    )
    .await;
    for index in 0..Readings::KEY_SAMPLES {
        let (key, query) = if index % 2 == 0 {
            ("n", "en")
        } else {
            ("backspace", "e")
        };
        press(
            view,
            cx,
            Sample::MoveChooserFilter,
            Keystroke::parse(key).unwrap(),
            move |view| view.perf_move_chooser_files(query) == Some(files),
        )
        .await;
    }
}

async fn press(
    view: &Entity<Foundation>,
    cx: &mut AsyncWindowContext,
    sample: Sample,
    key: Keystroke,
    ready: impl Fn(&Foundation) -> bool + 'static,
) {
    let owner = view.clone();
    let count = sample_count(sample);
    cx.update(|window, _| {
        window.on_next_frame(move |window, cx| {
            require_foreground(window);
            let requested = measurement::now();
            window.dispatch_keystroke(key, cx);
            mark_ready_frame(window, cx, owner, sample, requested, ready);
        });
    })
    .expect("schedule edit assist key");
    wait(
        view,
        cx,
        |_| sample_count(sample) > count,
        &format!("submitted {sample:?} key"),
    )
    .await;
}

fn mark_ready_frame(
    window: &Window,
    cx: &App,
    view: Entity<Foundation>,
    sample: Sample,
    requested: f64,
    ready: impl Fn(&Foundation) -> bool + 'static,
) {
    // Next-frame callbacks run before the draw. The UI's own invalidation
    // schedules the draw that shows the edit or the adopted filter result.
    if ready(view.read(cx)) {
        let ready_at = measurement::now();
        update_readings(|run| run.expect_frame(sample, requested, ready_at));
    } else {
        window.on_next_frame(move |window, cx| {
            require_foreground(window);
            mark_ready_frame(window, cx, view, sample, requested, ready);
        });
    }
}

async fn wait(
    view: &Entity<Foundation>,
    cx: &mut AsyncWindowContext,
    ready: impl Fn(&Foundation) -> bool,
    waiting: &str,
) {
    language_wait(
        view,
        cx,
        Instant::now() + Duration::from_secs(10),
        ready,
        &format!("{SCENE}: {waiting}"),
    )
    .await;
}

fn update_readings<T>(update: impl FnOnce(&mut Readings) -> T) -> T {
    measurement::record(|m| update(m.edit_assist.as_mut().unwrap())).expect("edit assist readings")
}

fn sample_count(sample: Sample) -> usize {
    update_readings(|run| run.sample_count(sample))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_assist_is_a_dispatched_perf_workload() {
        assert!(std::ptr::fn_addr_eq(
            super::super::in_memory_workload(SCENE).unwrap(),
            run_edit_assist as super::super::InMemoryWorkload,
        ));
    }
}
