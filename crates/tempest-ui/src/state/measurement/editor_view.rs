//! Samples belong to paint work adopted by the native submission journal.
use super::{Serialize, submitted_paint};

#[derive(Clone, Copy, Debug)]
pub struct EditorViewPaint {
    pub document: u64,
    pub version: u64,
    pub scroll: f32,
    pub wrap_width: Option<f32>,
    pub guides: bool,
    pub sticky: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct EditorViewFrame {
    pub paint: EditorViewPaint,
    pub draw_start: f64,
    pub submitted: f64,
}

#[derive(Default, Debug, Serialize)]
pub struct EditorViewReadings {
    pub complete: bool,
    pub wrapped_rows: usize,
    pub wrap_rewrap_ms: Option<f64>,
    pub wrap_scroll_ms: Vec<f64>,
    pub wrap_keystroke_ms: Vec<f64>,
    pub guides_sticky_scroll_ms: Vec<f64>,
    pub column_block_keystroke_ms: Vec<f64>,
    pub split_scroll_ms: Vec<f64>,
    #[serde(skip)]
    paint: Option<(EditorViewPaint, f64)>,
    #[serde(skip)]
    frames: Vec<EditorViewFrame>,
}

impl EditorViewReadings {
    pub const SCROLL_SAMPLES: usize = 300;
    pub const KEY_SAMPLES: usize = 100;

    pub(crate) fn painted(&mut self, paint: EditorViewPaint, at: f64) {
        self.paint = Some((paint, at));
    }

    pub(super) fn submitted(&mut self, draw_start: f64, submitted: f64) {
        if let Some(paint) = submitted_paint(&mut self.paint, draw_start, submitted) {
            self.frames.push(EditorViewFrame {
                paint,
                draw_start,
                submitted,
            });
        }
    }

    pub fn frame_after(
        &self,
        requested: f64,
        accepts: impl Fn(EditorViewPaint) -> bool,
    ) -> Option<EditorViewFrame> {
        let first = self
            .frames
            .partition_point(|frame| frame.draw_start < requested);
        self.frames[first..]
            .iter()
            .copied()
            .find(|frame| accepts(frame.paint))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::measurement::Measurement;

    #[test]
    fn only_the_first_matching_submitted_editor_paint_counts() {
        let mut m = Measurement {
            editor_view: Some(EditorViewReadings::default()),
            ..Measurement::default()
        };
        let paint = EditorViewPaint {
            document: 7,
            version: 3,
            scroll: 40.,
            wrap_width: Some(400.),
            guides: false,
            sticky: false,
        };
        let capture = |m: &mut Measurement, paint, at| {
            m.editor_view.as_mut().unwrap().painted(paint, at);
        };
        let sample = |m: &Measurement| {
            m.editor_view.as_ref().unwrap().frame_after(5., |paint| {
                paint.document == 7 && paint.version == 3 && paint.scroll == 40.
            })
        };

        capture(&mut m, paint, 4.5);
        m.submitted(4., 5.5, None, None);
        capture(
            &mut m,
            EditorViewPaint {
                version: 2,
                ..paint
            },
            6.5,
        );
        m.submitted(6., 7., None, None);
        capture(
            &mut m,
            EditorViewPaint {
                scroll: 20.,
                ..paint
            },
            8.5,
        );
        m.submitted(8., 9., None, None);
        capture(&mut m, paint, 11.);
        m.submitted(10., 10.5, None, None);
        assert!(sample(&m).is_none());

        m.submitted(10.75, 12., None, None);
        capture(&mut m, paint, 13.5);
        m.submitted(13., 14., None, None);
        let frame = sample(&m).unwrap();
        assert_eq!((frame.draw_start, frame.submitted), (10.75, 12.));
    }
}
