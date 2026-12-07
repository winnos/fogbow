//! Attribute edit-assist samples to native draws after their workload is ready.
use super::Serialize;

#[derive(Clone, Copy, Debug)]
pub enum EditAssistSample {
    WordExpansion,
    HistoryFilter,
    HistoryScroll,
    MoveChooserFilter,
}

#[derive(Debug)]
struct FrameRequest {
    sample: EditAssistSample,
    requested: f64,
    readiness: FrameReadiness,
}

#[derive(Debug)]
enum FrameReadiness {
    BeforeDraw(f64),
    HistoryPaint {
        has_match: bool,
        painted: Option<f64>,
    },
}

#[derive(Debug, Default, Serialize)]
pub struct EditAssistReadings {
    pub complete: bool,
    pub history_entries: usize,
    pub history_entry_bytes: usize,
    pub chooser_files: usize,
    pub word_expansion_exhaust_ms: Option<f64>,
    word_expansion_press_ms: Vec<f64>,
    paste_history_filter_ms: Vec<f64>,
    paste_history_scroll_ms: Vec<f64>,
    move_chooser_filter_ms: Vec<f64>,
    #[serde(skip)]
    frame: Option<FrameRequest>,
}

impl EditAssistReadings {
    pub const KEY_SAMPLES: usize = 100;
    pub const SCROLL_SAMPLES: usize = 300;
    pub const HISTORY_ENTRIES: usize = 2_000;
    pub const HISTORY_ENTRY_BYTES: usize = 64 * 1024;
    pub const CHOOSER_FILES: usize = 4_999;

    pub fn expect_frame(&mut self, sample: EditAssistSample, requested: f64, ready: f64) {
        assert!(self.frame.is_none());
        assert!(ready >= requested);
        self.frame = Some(FrameRequest {
            sample,
            requested,
            readiness: FrameReadiness::BeforeDraw(ready),
        });
    }

    pub fn expect_history_filter(&mut self, has_match: bool, requested: f64) {
        assert!(self.frame.is_none());
        self.frame = Some(FrameRequest {
            sample: EditAssistSample::HistoryFilter,
            requested,
            readiness: FrameReadiness::HistoryPaint {
                has_match,
                painted: None,
            },
        });
    }

    pub(crate) fn expected_history_match(&self) -> Option<bool> {
        match self.frame.as_ref()?.readiness {
            FrameReadiness::HistoryPaint { has_match, .. } => Some(has_match),
            FrameReadiness::BeforeDraw(_) => None,
        }
    }

    pub(crate) fn history_filter_painted(&mut self, has_match: bool, at: f64) {
        if let Some(FrameRequest {
            requested,
            readiness:
                FrameReadiness::HistoryPaint {
                    has_match: expected,
                    painted,
                },
            ..
        }) = &mut self.frame
            && *expected == has_match
            && at >= *requested
        {
            *painted = Some(at);
        }
    }

    pub fn sample_count(&self, sample: EditAssistSample) -> usize {
        match sample {
            EditAssistSample::WordExpansion => self.word_expansion_press_ms.len(),
            EditAssistSample::HistoryFilter => self.paste_history_filter_ms.len(),
            EditAssistSample::HistoryScroll => self.paste_history_scroll_ms.len(),
            EditAssistSample::MoveChooserFilter => self.move_chooser_filter_ms.len(),
        }
    }

    pub(super) fn submitted(&mut self, draw_start: f64, submitted: f64) {
        if !self
            .frame
            .as_ref()
            .is_some_and(|frame| match frame.readiness {
                FrameReadiness::BeforeDraw(ready) => ready <= draw_start && draw_start <= submitted,
                FrameReadiness::HistoryPaint { painted, .. } => {
                    painted.is_some_and(|at| draw_start <= at && at <= submitted)
                }
            })
        {
            return;
        }
        let frame = self.frame.take().unwrap();
        match frame.sample {
            EditAssistSample::WordExpansion => self
                .word_expansion_press_ms
                .push(submitted - frame.requested),
            EditAssistSample::HistoryFilter => self
                .paste_history_filter_ms
                .push(submitted - frame.requested),
            EditAssistSample::HistoryScroll => {
                self.paste_history_scroll_ms.push(submitted - draw_start)
            }
            EditAssistSample::MoveChooserFilter => self
                .move_chooser_filter_ms
                .push(submitted - frame.requested),
        }
    }

    pub fn finish(&mut self) -> Result<(), &'static str> {
        if self.history_entries != Self::HISTORY_ENTRIES
            || self.history_entry_bytes != Self::HISTORY_ENTRY_BYTES
            || self.chooser_files != Self::CHOOSER_FILES
            || self.word_expansion_exhaust_ms.is_none()
            || self.word_expansion_press_ms.len() != Self::KEY_SAMPLES
            || self.paste_history_filter_ms.len() != Self::KEY_SAMPLES
            || self.paste_history_scroll_ms.len() != Self::SCROLL_SAMPLES
            || self.move_chooser_filter_ms.len() != Self::KEY_SAMPLES
        {
            return Err("perf-edit-assist: incomplete fixtures or samples");
        }
        self.complete = true;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::measurement::Measurement;

    #[test]
    fn only_the_first_draw_started_after_workload_readiness_counts() {
        let mut m = Measurement {
            edit_assist: Some(EditAssistReadings::default()),
            ..Measurement::default()
        };
        m.submitted(2., 3., None, None);
        let readings = m.edit_assist.as_mut().unwrap();
        assert!(readings.word_expansion_press_ms.is_empty());
        readings.expect_frame(EditAssistSample::WordExpansion, 4., 8.);
        m.submitted(7., 9., None, None);
        assert!(
            m.edit_assist
                .as_ref()
                .unwrap()
                .word_expansion_press_ms
                .is_empty()
        );
        m.submitted(9., 11., None, None);
        m.submitted(12., 13., None, None);
        let readings = m.edit_assist.as_mut().unwrap();
        assert_eq!(readings.word_expansion_press_ms, [7.]);
        readings.expect_frame(EditAssistSample::HistoryScroll, 14., 14.);
        m.submitted(18., 19., None, None);
        assert_eq!(
            m.edit_assist.as_ref().unwrap().paste_history_scroll_ms,
            [1.]
        );
    }

    #[test]
    fn history_filter_counts_only_a_submission_with_the_current_results_painted() {
        let mut readings = EditAssistReadings::default();
        readings.expect_history_filter(false, 4.);
        readings.history_filter_painted(false, 3.);
        readings.history_filter_painted(true, 6.);
        readings.submitted(5., 7.);
        assert!(readings.paste_history_filter_ms.is_empty());

        readings.history_filter_painted(false, 9.);
        readings.submitted(10., 11.);
        assert!(readings.paste_history_filter_ms.is_empty());
        readings.history_filter_painted(false, 13.);
        readings.submitted(12., 14.);
        readings.submitted(15., 16.);
        assert_eq!(readings.paste_history_filter_ms, [10.]);
    }
}
