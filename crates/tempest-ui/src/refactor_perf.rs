//! Synthetic inputs and paint stamps for the refactor performance scene.
use super::{now, record};
use crate::{
    foundation::Foundation,
    intentions::IntentionsPopup,
    refactor::Origin,
    state::{
        measurement::{RefactorOperation, RefactorReadings, RefactorSurface},
        refactor::EditPlan,
    },
    theme_adapter::ThemeAdapter,
};
use gpui::{
    AnyElement, App, Bounds, Context, Pixels, Point, ScrollStrategy, UniformListDecoration, Window,
    canvas, prelude::*,
};
use std::{ops::Range, sync::Arc};
use tempest_lsp::code_action::Action;

pub(crate) fn refactor_measurement_active() -> bool {
    // Without a measurement session, record does not lock anything or run the closure.
    record(|m| m.refactor.is_some()).unwrap_or(false)
}

#[derive(Clone, Copy)]
pub enum RefactorSampleKind {
    OpenActions,
    Filter,
    ScrollActions,
    OpenPreview,
    ScrollPreview,
}

pub(crate) struct RefactorListPaint {
    surface: RefactorSurface,
    non_edit_rows: usize,
}

impl RefactorListPaint {
    pub(crate) fn actions(revision: u64) -> Self {
        Self {
            surface: RefactorSurface::Actions { revision },
            non_edit_rows: 1, // The synthetic actions share a single section.
        }
    }

    pub(crate) fn preview(files: usize, extra_rows: usize) -> Self {
        Self {
            surface: RefactorSurface::Preview { files },
            non_edit_rows: files + extra_rows,
        }
    }
}

impl UniformListDecoration for RefactorListPaint {
    fn compute(
        &self,
        visible_range: Range<usize>,
        bounds: Bounds<Pixels>,
        offset: Point<Pixels>,
        _: Pixels,
        item_count: usize,
        _: &mut Window,
        _: &mut App,
    ) -> AnyElement {
        let surface = self.surface;
        let rows = item_count.saturating_sub(self.non_edit_rows);
        let minimum_visible = match surface {
            RefactorSurface::Actions { .. } => 2, // Section and first action.
            RefactorSurface::Preview { .. } => 3, // Conflict, file header and first edit.
        };
        let visible = visible_range.len() >= minimum_visible && bounds.size.width > Pixels::ZERO;
        // Decorations paint after the visible rows. The submission journal
        // pairs this stamp with the draw that actually reached the window.
        canvas(
            |_, _, _| (),
            move |_, (), _, _| {
                if visible {
                    record(|m| {
                        if let Some(readings) = &mut m.refactor {
                            readings.painted(surface, rows, offset.y.into(), now());
                        }
                    });
                }
            },
        )
        .into_any_element()
    }
}

impl Foundation {
    pub fn begin_perf_refactor_actions(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<()> {
        let document = self.documents.active()?;
        if document.buffer.is_none() || self.lsp_session.is_some() {
            return None;
        }
        let document = document.id;
        self.focus_editor(window, cx);
        self.select_at(0, false, false, cx);
        let raw = Arc::new(serde_json::Value::Null);
        let actions = (0..RefactorReadings::ACTIONS)
            .map(|index| {
                let group = if index % 2 == 0 { "alpha" } else { "beta" };
                Action {
                    title: format!("Fix {group} reference {index}"),
                    kind: Some("quickfix".into()),
                    preferred: false,
                    edit: None,
                    command: None,
                    raw: raw.clone(),
                }
            })
            .collect();
        record(|m| {
            let readings = m.refactor.insert(RefactorReadings::default());
            readings.start(RefactorOperation::OpenActions, now());
        })?;
        let max_rows = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        self.intentions = Some(IntentionsPopup::new(document, 0, max_rows));
        self.adopt_intentions(actions, cx);
        window.notify_text_input_changed(&self.focus_handle);
        self.reset_caret(cx);
        Some(())
    }

    pub fn begin_perf_refactor_filter(&self) -> Option<()> {
        let revision = self.intentions.as_ref()?.input.revision + 1;
        start_sample(RefactorOperation::Filter { revision })
    }

    pub fn begin_perf_refactor_preview(&mut self, cx: &mut Context<Self>) -> Option<()> {
        let root = self.canonical_file_operation_root.as_deref()?;
        let plan = EditPlan::synthetic_for_measurement(root);
        self.close_intentions(cx);
        let mut origin = Origin::new(&plan.label);
        origin.preview = true;
        start_sample(RefactorOperation::OpenPreview)?;
        self.start_refactor(plan, origin, cx);
        self.refactor
            .preview
            .as_mut()?
            .select_first_measurement_file();
        Some(())
    }

    pub fn scroll_perf_refactor(
        &self,
        preview: bool,
        row: usize,
        cx: &mut Context<Self>,
    ) -> Option<()> {
        let scroll = if preview {
            self.refactor.preview.as_ref()?.measurement_scroll()
        } else {
            self.intentions.as_ref()?.measurement_scroll()
        };
        let previous = scroll.0.borrow().base_handle.offset().y.into();
        start_sample(if preview {
            RefactorOperation::ScrollPreview { previous }
        } else {
            RefactorOperation::ScrollActions { previous }
        })?;
        scroll.scroll_to_item_strict(row, ScrollStrategy::Top);
        cx.notify();
        Some(())
    }

    pub fn perf_refactor_sample_count(&self, kind: RefactorSampleKind) -> usize {
        record(|m| {
            m.refactor.as_ref().map_or(0, |readings| match kind {
                RefactorSampleKind::OpenActions => {
                    usize::from(readings.code_action_open_ms.is_some())
                }
                RefactorSampleKind::Filter => readings.code_action_filter_ms.len(),
                RefactorSampleKind::ScrollActions => readings.code_action_scroll_ms.len(),
                RefactorSampleKind::OpenPreview => {
                    usize::from(readings.refactor_preview_open_ms.is_some())
                }
                RefactorSampleKind::ScrollPreview => readings.refactor_preview_scroll_ms.len(),
            })
        })
        .unwrap_or(0)
    }

    pub fn perf_refactor_sample_completed(
        &self,
        kind: RefactorSampleKind,
        previous: usize,
    ) -> bool {
        self.perf_refactor_sample_count(kind) > previous
    }

    pub fn finish_perf_refactor(&self) -> Result<(), &'static str> {
        if self.lsp_session.is_some() {
            return Err("refactor workload unexpectedly started a language server");
        }
        record(|m| {
            m.refactor
                .as_mut()
                .ok_or("missing refactor measurements")?
                .finish()
        })
        .ok_or("measurement disabled")?
    }
}

fn start_sample(operation: RefactorOperation) -> Option<()> {
    record(|m| {
        m.refactor.as_mut()?.start(operation, now());
        Some(())
    })
    .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{documents::Documents, refactor::Application};
    use std::time::Duration;

    #[test]
    fn synthetic_preview_plan_cannot_be_applied_or_write_a_file() {
        let root = tempfile::tempdir().unwrap();
        let plan = EditPlan::synthetic_for_measurement(root.path());
        assert_eq!(plan.files.len(), 500);
        assert_eq!(
            plan.files
                .iter()
                .map(|file| file.changes.len())
                .sum::<usize>(),
            10_000
        );
        let error = Application::begin(plan, &mut Documents::default(), Duration::ZERO)
            .err()
            .expect("applying synthetic snapshots must be refused");
        assert_eq!(error.conflicts[0].reason, "Synthetic measurement snapshots");
        assert_eq!(root.path().read_dir().unwrap().count(), 0);
    }

    #[gpui::test]
    fn a_queued_filter_start_is_not_ready_before_it_runs(cx: &mut gpui::TestAppContext) {
        let fixture = crate::run_tests::Fixture::new(cx, true);
        let owner = fixture.view(cx);
        let mut visual = gpui::VisualTestContext::from_window(fixture.window.into(), cx);
        let path = fixture.project.join("README.md");
        std::fs::write(&path, "# Context actions\n").unwrap();
        visual.update(|_, cx| owner.update(cx, |view, cx| view.open_document(path, cx)));
        visual.run_until_parked();

        let _session = super::super::tests::SessionGuard::new();
        let opened = visual.update(|window, cx| {
            owner.update(cx, |view, cx| {
                view.begin_perf_refactor_actions(window, cx).unwrap()
            });
            now()
        });
        visual.run_until_parked();
        record(|m| m.submitted(opened, now(), None, None));
        let kind = RefactorSampleKind::Filter;

        for stroke in ["p", "backspace"] {
            let previous = visual.read(|cx| owner.read(cx).perf_refactor_sample_count(kind));
            visual.update(|window, cx| {
                let callback_owner = owner.clone();
                window.on_next_frame(move |window, cx| {
                    callback_owner
                        .read(cx)
                        .begin_perf_refactor_filter()
                        .unwrap();
                    window.dispatch_keystroke(gpui::Keystroke::parse(stroke).unwrap(), cx);
                });
                assert!(
                    !owner
                        .read(cx)
                        .perf_refactor_sample_completed(kind, previous),
                    "queued filter reported ready before its callback ran"
                );
            });

            let started = visual.update(|window, cx| {
                window.simulate_next_frame(cx);
                now()
            });
            visual.run_until_parked();
            visual.read(|cx| {
                assert!(
                    !owner
                        .read(cx)
                        .perf_refactor_sample_completed(kind, previous)
                );
            });
            record(|m| m.submitted(started, now(), None, None));
            visual.read(|cx| {
                assert!(
                    owner
                        .read(cx)
                        .perf_refactor_sample_completed(kind, previous)
                );
            });
        }
    }

    #[gpui::test]
    fn real_lists_stamp_open_filter_and_scroll_frames(cx: &mut gpui::TestAppContext) {
        let fixture = crate::run_tests::Fixture::new(cx, true);
        let owner = fixture.view(cx);
        let mut visual = gpui::VisualTestContext::from_window(fixture.window.into(), cx);
        let path = fixture.project.join("README.md");
        std::fs::write(&path, "# Context actions\n").unwrap();
        visual.update(|_, cx| owner.update(cx, |view, cx| view.open_document(path, cx)));
        visual.run_until_parked();

        let _session = super::super::tests::SessionGuard::new();
        assert!(!refactor_measurement_active());
        let mut frame = |update: &mut dyn FnMut(&mut Window, &mut App)| {
            let started = visual
                .update_window(fixture.window.into(), |_, window, cx| {
                    update(window, cx);
                    now()
                })
                .unwrap();
            visual.run_until_parked();
            record(|m| m.submitted(started, now(), None, None));
        };

        frame(&mut |window, cx| {
            owner.update(cx, |view, cx| {
                view.begin_perf_refactor_actions(window, cx).unwrap()
            });
        });
        assert_eq!(
            record(|m| m.refactor.as_ref().unwrap().action_count),
            Some(5_000)
        );

        for stroke in ["p", "backspace"] {
            frame(&mut |window, cx| {
                owner.read(cx).begin_perf_refactor_filter().unwrap();
                window.dispatch_keystroke(gpui::Keystroke::parse(stroke).unwrap(), cx);
            });
        }
        assert_eq!(
            record(|m| m.refactor.as_ref().unwrap().code_action_filter_ms.len()),
            Some(2)
        );

        frame(&mut |_, cx| {
            owner.update(cx, |view, cx| {
                view.scroll_perf_refactor(false, 60, cx).unwrap()
            });
        });
        assert_eq!(
            record(|m| m.refactor.as_ref().unwrap().code_action_scroll_ms.len()),
            Some(1)
        );

        frame(&mut |_, cx| {
            owner.update(cx, |view, cx| view.begin_perf_refactor_preview(cx).unwrap());
        });
        assert_eq!(
            record(|m| m.refactor.as_ref().unwrap().preview_edit_count),
            Some(10_000)
        );
        frame(&mut |_, cx| {
            owner.update(cx, |view, cx| {
                view.scroll_perf_refactor(true, 120, cx).unwrap()
            });
        });
        assert_eq!(
            record(|m| m
                .refactor
                .as_ref()
                .unwrap()
                .refactor_preview_scroll_ms
                .len()),
            Some(1)
        );
        visual.read(|cx| {
            let view = owner.read(cx);
            assert!(view.lsp_session.is_none());
            assert!(!view.refactor.preview.as_ref().unwrap().can_apply());
        });
    }
}
