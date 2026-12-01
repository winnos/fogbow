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
    ready: f64,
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
            ready,
        });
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
            .is_some_and(|frame| frame.ready <= draw_start && draw_start <= submitted)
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
        assert!(readings.paste_history_filter_ms.is_empty());
        readings.expect_frame(EditAssistSample::HistoryFilter, 4., 8.);
        m.submitted(7., 9., None, None);
        assert!(
            m.edit_assist
                .as_ref()
                .unwrap()
                .paste_history_filter_ms
                .is_empty()
        );
        m.submitted(9., 11., None, None);
        m.submitted(12., 13., None, None);
        let readings = m.edit_assist.as_mut().unwrap();
        assert_eq!(readings.paste_history_filter_ms, [7.]);
        readings.expect_frame(EditAssistSample::HistoryScroll, 14., 14.);
        m.submitted(18., 19., None, None);
        assert_eq!(
            m.edit_assist.as_ref().unwrap().paste_history_scroll_ms,
            [1.]
        );
    }
}
