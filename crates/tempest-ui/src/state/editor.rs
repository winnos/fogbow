//! Viewport arithmetic; no document-wide layout or widest-line scan.
use std::{collections::HashMap, ops::Range, sync::Arc};
use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};

pub fn visible_lines(scroll: f32, height: f32, line_height: f32, count: usize) -> Range<usize> {
    let first = (scroll.max(0.) / line_height).floor() as usize;
    first.saturating_sub(1).min(count)
        ..(((scroll.max(0.) + height.max(0.)) / line_height)
            .ceil()
            .max(0.) as usize)
            .saturating_add(1)
            .min(count)
}

pub fn gutter_width(count: usize, cell: f32, min_digits: usize, padding: f32) -> f32 {
    let digits = count.max(1).ilog10() as usize + 1;
    padding + digits.max(min_digits) as f32 * cell
}

pub struct GutterMetrics {
    pub pad_left: f32,
    pub marker_lane: f32,
    pub pad_right: f32,
    pub min_digits: usize,
}

#[derive(Clone)]
pub struct GutterLanes {
    pub diagnostics: Range<f32>,
    pub numbers: Range<f32>,
    pub run: Range<f32>,
    pub change: Range<f32>,
    pub fold: Range<f32>,
    pub coverage: Range<f32>,
    pub bookmark: Range<f32>,
    pub width: f32,
}

pub struct GutterHits {
    pub breakpoint: Range<f32>,
    pub run: Range<f32>,
    pub change: Range<f32>,
    pub fold: Range<f32>,
    pub coverage: Range<f32>,
}

impl GutterLanes {
    pub fn new(
        count: usize,
        cell: f32,
        metrics: GutterMetrics,
        run_lane: f32,
        change_lane: f32,
    ) -> Self {
        let marker_end = metrics.pad_left + metrics.marker_lane;
        let width = gutter_width(
            count,
            cell,
            metrics.min_digits,
            marker_end + metrics.pad_right + change_lane + run_lane,
        );
        let fold_start = width - metrics.pad_right;
        let change_start = fold_start - change_lane;
        let run_start = change_start - run_lane;
        Self {
            diagnostics: metrics.pad_left..marker_end,
            numbers: marker_end..run_start,
            run: run_start..change_start,
            change: change_start..fold_start,
            fold: fold_start..width,
            coverage: width..width,
            bookmark: width..width,
            width,
        }
    }

    pub fn with_coverage_lane(mut self, lane: f32) -> Self {
        self.coverage = self.width..self.width + lane;
        self.width = self.coverage.end;
        self
    }

    pub fn with_bookmark_lane(mut self, lane: f32) -> Self {
        self.bookmark = self.width..self.width + lane;
        self.width = self.bookmark.end;
        self
    }

    pub fn hits(&self, has_change: bool) -> GutterHits {
        let mut change = self.change.clone();
        let mut breakpoint = self.numbers.clone();
        if !has_change || change.is_empty() {
            change.end = change.start;
        } else if self.run.is_empty() {
            change.start -= self.fold.end - self.fold.start;
            breakpoint.end = breakpoint.end.min(change.start);
        }
        GutterHits {
            breakpoint,
            run: self.run.clone(),
            change,
            fold: self.fold.clone(),
            coverage: self.coverage.clone(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Viewport {
    /// Visible rows in display coordinates, including overscan.
    pub visible: Range<usize>,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub content_width: f32,
    pub content_height: f32,
    pub hovered: bool,
    pub scrolling: bool,
    pub reveal_caret: bool,
    pub last_head: Option<usize>,
    pub settled_input_head: Option<usize>,
    pub settled_input_find: Option<usize>,
    pub segment_version: Option<(u64, u64)>,
    pub tab_width: usize,
    pub segments: HashMap<usize, Arc<LineSegments>>,
    pub glyph_widths: HashMap<String, f32>,
    pub inlays: crate::state::inlay_hints::Snapshot,
    /// The first fully visible row's byte and the scroll offset from that row.
    pub top_text: Option<(usize, f32)>,
    pub restore_top: bool,
    pub wrap: Option<std::rc::Rc<super::wrap::WrapMap>>,
    pub top_inset: f32,
    pub(crate) sticky: super::sticky::Headers,
}
impl Viewport {
    pub fn sync_segments(&mut self, version: (u64, u64), tab_width: usize) {
        if self.tab_width != tab_width {
            self.content_width = 0.;
            self.reveal_caret = true;
        }
        if self.segment_version != Some(version) || self.tab_width != tab_width {
            self.segments.clear();
            self.segment_version = Some(version);
            self.tab_width = tab_width;
        }
    }
    pub fn invalidate_font(&mut self) {
        self.segment_version = None;
        self.segments.clear();
        self.glyph_widths.clear();
        self.content_width = 0.;
        self.reveal_caret = true;
    }

    pub fn scroll_to(&mut self, x: f32, y: f32) {
        self.x = x.clamp(0., (self.content_width - self.width).max(0.));
        self.y = y.clamp(0., (self.content_height - self.height).max(0.));
    }
    pub fn reveal(&mut self, x: f32, y: f32, line: f32) {
        let left = if x < self.x {
            x
        } else {
            self.x.max(x - self.width + line)
        };
        let top = if y < self.y + self.top_inset {
            y - self.top_inset
        } else {
            self.y.max(y + line - self.height)
        };
        self.scroll_to(left, top);
        self.reveal_caret = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn visible_line_range_for_scroll_offset() {
        assert_eq!(visible_lines(0., 100., 20., 500_000), 0..6);
        assert_eq!(visible_lines(401., 100., 20., 500_000), 19..27);
        assert_eq!(visible_lines(9980., 100., 20., 500), 498..500);
        assert_eq!(visible_lines(0., 100., 20., 0), 0..0);
    }
    #[test]
    fn gutter_width_grows_only_with_digit_count() {
        assert_eq!(gutter_width(1, 8., 3, 34.), gutter_width(999, 8., 3, 34.));
        assert_eq!(gutter_width(1000, 8., 3, 34.), 66.);
        assert_eq!(gutter_width(9999, 8., 3, 34.), 66.);
        assert_eq!(gutter_width(10000, 8., 3, 34.), 74.);
    }
    fn lanes(count: usize, run: f32) -> GutterLanes {
        GutterLanes::new(
            count,
            8.25,
            GutterMetrics {
                pad_left: 6.,
                marker_lane: 10.,
                pad_right: 14.,
                min_digits: 3,
            },
            run,
            5.,
        )
    }

    #[test]
    fn lanes_match_the_old_width_sum_without_a_run_lane() {
        for count in [0, 1, 999, 1000, 100_000] {
            let lanes = lanes(count, 0.);
            assert_eq!(lanes.width, gutter_width(count, 8.25, 3, 35.));
            assert_eq!(lanes.diagnostics, 6.0..16.0);
            assert_eq!(lanes.numbers.start, 16.);
        }
    }

    #[test]
    fn the_fold_strip_is_the_last_pad_right_pixels_with_or_without_a_run_lane() {
        for run in [0., 16.] {
            let lanes = lanes(1000, run);
            assert_eq!(lanes.fold, (lanes.width - 14.)..lanes.width);
            assert_eq!(lanes.hits(true).fold, lanes.fold);
        }
    }

    #[test]
    fn numbers_end_at_the_run_lane_or_the_change_lane() {
        let without_run = lanes(1000, 0.);
        assert_eq!(without_run.numbers.end, without_run.change.start);
        let with_run = lanes(1000, 16.);
        assert_eq!(with_run.numbers.end, with_run.run.start);
        assert_eq!(with_run.run.end, with_run.change.start);
        assert_eq!(with_run.numbers.end, without_run.numbers.end);
    }

    #[test]
    fn gutter_hit_ranges_are_pairwise_disjoint_with_the_run_lane() {
        let hits = lanes(1000, 16.).hits(true);
        let ranges = [hits.breakpoint, hits.run, hits.change, hits.fold];
        for (i, range) in ranges.iter().enumerate() {
            assert!(!range.is_empty());
            assert!(ranges[i + 1..].iter().all(|next| range.end <= next.start));
        }
    }

    #[test]
    fn the_change_hit_extension_is_clipped_only_when_the_run_lane_is_present() {
        let without_run = lanes(1000, 0.);
        let x = without_run.change.start - 1.;
        assert_eq!(
            without_run.hits(true).change.start,
            without_run.change.start - 14.
        );
        assert!(without_run.hits(true).change.contains(&x));
        assert!(!without_run.hits(true).breakpoint.contains(&x));
        assert!(without_run.hits(false).breakpoint.contains(&x));
        assert!(without_run.hits(false).change.is_empty());

        let with_run = lanes(1000, 16.);
        assert_eq!(with_run.hits(true).change.start, with_run.run.end);
    }

    #[test]
    fn bookmark_gutter_appends_without_changing_other_lanes_or_hit_ranges() {
        for run in [0., 16.] {
            for coverage in [0., 4.] {
                let original = lanes(1000, run).with_coverage_lane(coverage);
                for width in [0., 14.] {
                    let extended = original.clone().with_bookmark_lane(width);
                    assert_eq!(extended.bookmark, original.width..original.width + width);
                    assert_eq!(extended.width, original.width + width);
                    assert_eq!(extended.diagnostics, original.diagnostics);
                    assert_eq!(extended.numbers, original.numbers);
                    assert_eq!(extended.run, original.run);
                    assert_eq!(extended.change, original.change);
                    assert_eq!(extended.fold, original.fold);
                    assert_eq!(extended.coverage, original.coverage);
                    assert_eq!(extended.coverage.end, extended.bookmark.start);
                    for has_change in [true, false] {
                        let before = original.hits(has_change);
                        let after = extended.hits(has_change);
                        assert_eq!(after.breakpoint, before.breakpoint);
                        assert_eq!(after.run, before.run);
                        assert_eq!(after.change, before.change);
                        assert_eq!(after.fold, before.fold);
                        assert_eq!(after.coverage, before.coverage);
                    }
                }
            }
        }
    }

    #[test]
    fn scroll_and_reveal_clamp_to_the_laid_out_extent() {
        let mut v = Viewport {
            width: 100.,
            height: 100.,
            content_width: 300.,
            content_height: 1000.,
            ..Default::default()
        };
        v.scroll_to(500., 2000.);
        assert_eq!((v.x, v.y), (200., 900.));
        v.reveal(0., 20., 20.);
        assert_eq!((v.x, v.y), (0., 20.));
        v.reveal(200., 600., 20.);
        assert_eq!((v.x, v.y), (120., 520.));
    }

    #[test]
    fn sticky_inset_is_subtracted_when_revealing_an_overlaid_row() {
        let mut v = Viewport {
            y: 100.,
            height: 100.,
            content_height: 1000.,
            top_inset: 40.,
            ..Default::default()
        };
        v.reveal(0., 120., 20.);
        assert_eq!(v.y, 80.);
    }
}

/// The map stores only tabs, so ordinary lines need no offset table.
pub fn expand_tabs(text: &str, tab_width: usize) -> (String, Vec<(usize, usize)>) {
    expand_tabs_at(text, 0, tab_width)
}
pub fn display_byte(byte: usize, tabs: &[(usize, usize)]) -> usize {
    byte + tabs
        .iter()
        .rev()
        .find(|(tab, _)| *tab < byte)
        .map_or(0, |(_, extra)| *extra)
}

#[cfg(test)]
mod tab_tests {
    use super::*;
    #[test]
    fn tabs_keep_source_byte_positions_including_vietnamese() {
        let (expanded, tabs) = expand_tabs("a\tế\tb", 4);
        assert_eq!(expanded, "a   ế   b");
        assert_eq!(display_byte(1, &tabs), 1);
        assert_eq!(display_byte(2, &tabs), 4);
        assert_eq!(display_byte(5, &tabs), 7);
        assert_eq!(display_byte(6, &tabs), 10);
    }
}

/// Byte-sized chunks end at extended grapheme boundaries. Widths are font
/// metrics, not byte counts; a tab retains its column in the original line.
pub const LONG_LINE_BYTES: usize = super::file_policy::FILE_THRESHOLDS.long_line_bytes;
const SEGMENT_BYTES: usize = 1024;
#[derive(Debug, Clone)]
pub struct Segment {
    pub bytes: Range<usize>,
    pub x: f32,
    pub width: f32,
    pub column: usize,
    pub tab_width: usize,
}
#[derive(Debug)]
pub struct LineSegments {
    pub parts: Vec<Segment>,
    pub width: f32,
    pub len: usize,
}
impl LineSegments {
    pub fn new(
        text: &str,
        cell: f32,
        tab_width: usize,
        mut glyph_width: impl FnMut(&str) -> f32,
    ) -> Self {
        let tab_width = tab_width.max(1);
        let mut parts = Vec::new();
        let mut ascii_width = vec![0_f32; SEGMENT_BYTES + 2];
        for i in 1..ascii_width.len() {
            ascii_width[i] = ascii_width[i - 1] + cell;
        }
        let (mut start, mut x, mut column) = (0, 0_f64, 0);
        loop {
            let mut end = (start + SEGMENT_BYTES).min(text.len());
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            if end < text.len() {
                let mut cursor = GraphemeCursor::new(end, text.len(), true);
                if !cursor.is_boundary(text, 0).expect("complete line context") {
                    end = cursor
                        .next_boundary(text, 0)
                        .expect("complete line context")
                        .unwrap_or(text.len());
                }
            }
            let part = &text[start..end];
            let initial_column = column;
            // Most generated source is ASCII. Find only segment boundaries with
            // the Unicode cursor, avoiding a grapheme walk over every ASCII byte.
            let width = if part.is_ascii() && !part.contains('\t') {
                column += part.len();
                ascii_width[part.len()]
            } else {
                let mut width = 0_f32;
                for grapheme in part.graphemes(true) {
                    if grapheme == "\t" {
                        let spaces = tab_width - column % tab_width;
                        for _ in 0..spaces {
                            width += cell;
                        }
                        column += spaces;
                    } else {
                        width += if grapheme.is_ascii() {
                            cell
                        } else {
                            glyph_width(grapheme)
                        };
                        column += grapheme.chars().count();
                    }
                }
                width
            };
            parts.push(Segment {
                bytes: start..end,
                x: x as f32,
                width,
                column: initial_column,
                tab_width,
            });
            // Match local native f32 advances, but retain precise distant origins.
            x += f64::from(width);
            start = end;
            if start == text.len() {
                break;
            }
        }
        Self {
            parts,
            width: x as f32,
            len: text.len(),
        }
    }
    pub fn visible(&self, x: f32, width: f32) -> Range<usize> {
        let first = self.parts.partition_point(|p| p.x + p.width < x);
        let end = self.parts.partition_point(|p| p.x <= x + width);
        first.saturating_sub(1)..end.saturating_add(1).min(self.parts.len())
    }
    pub fn at_byte(&self, byte: usize) -> usize {
        self.parts
            .partition_point(|p| p.bytes.end <= byte)
            .min(self.parts.len() - 1)
    }
}

pub fn expand_tabs_at(
    text: &str,
    initial_column: usize,
    tab_width: usize,
) -> (String, Vec<(usize, usize)>) {
    let tab_width = tab_width.max(1);
    let mut result = String::with_capacity(text.len());
    let mut tabs = Vec::new();
    let mut column = initial_column;
    for (byte, ch) in text.char_indices() {
        if ch == '\t' {
            let spaces = tab_width - column % tab_width;
            result.extend(std::iter::repeat_n(' ', spaces));
            tabs.push((byte, result.len() - byte - 1));
            column += spaces;
        } else {
            result.push(ch);
            column += 1;
        }
    }
    (result, tabs)
}

pub fn source_byte(display: usize, tabs: &[(usize, usize)]) -> usize {
    let mut previous = 0;
    for &(byte, extra) in tabs {
        if display < byte + previous {
            break;
        }
        if display < byte + 1 + extra {
            return byte;
        }
        previous = extra;
    }
    display.saturating_sub(previous)
}

#[cfg(test)]
mod segment_tests {
    use super::*;
    #[test]
    fn segments_cover_a_long_line_without_splitting_a_grapheme() {
        let text = format!(
            "{}{}{}",
            "x".repeat(1023),
            "e\u{301}👩‍💻🇻🇳\t".repeat(1500),
            "z"
        );
        let index = LineSegments::new(&text, 8., 4, |_| 8.);
        let boundaries: Vec<_> = text
            .grapheme_indices(true)
            .map(|(i, _)| i)
            .chain(std::iter::once(text.len()))
            .collect();
        assert_eq!(index.parts.first().unwrap().bytes.start, 0);
        assert_eq!(index.parts.last().unwrap().bytes.end, text.len());
        for (i, part) in index.parts.iter().enumerate() {
            assert!(boundaries.contains(&part.bytes.start));
            assert!(boundaries.contains(&part.bytes.end));
            assert!(part.bytes.len() <= SEGMENT_BYTES + 16);
            if i > 0 {
                assert_eq!(index.parts[i - 1].bytes.end, part.bytes.start);
                assert!((index.parts[i - 1].x + index.parts[i - 1].width - part.x).abs() < 0.02);
            }
        }
        assert!(
            index.parts[0].bytes.end > 1024,
            "do not split the combining cluster"
        );
        let visible = index.visible(20_000., 100.);
        assert!(visible.len() <= 4 && visible.start > 0);
        assert_eq!(index.at_byte(index.parts[1].bytes.start), 1);
        assert_eq!(index.at_byte(text.len()), index.parts.len() - 1);
    }
    #[test]
    fn segment_tabs_keep_the_original_columns_and_reverse_map() {
        let text = format!("{}e\u{301}\tế\tz", "a".repeat(1023));
        let index = LineSegments::new(&text, 8., 4, |_| 8.);
        let part = &index.parts[1];
        let (expanded, tabs) =
            expand_tabs_at(&text[part.bytes.clone()], part.column, part.tab_width);
        assert_eq!(part.column, 1025);
        assert_eq!(expanded, "   ế   z");
        for byte in [0, 1, 4, 5, 6] {
            assert_eq!(source_byte(display_byte(byte, &tabs), &tabs), byte);
        }
        assert_eq!(source_byte(2, &tabs), 0);
        assert_eq!(source_byte(8, &tabs), 4);
    }
}

#[cfg(test)]
mod coverage_tests {
    use super::*;

    fn gutter(run: f32) -> GutterLanes {
        GutterLanes::new(
            1_000,
            8.25,
            GutterMetrics {
                pad_left: 6.,
                marker_lane: 10.,
                pad_right: 14.,
                min_digits: 3,
            },
            run,
            5.,
        )
    }

    #[test]
    fn a_coverage_lane_is_appended_and_leaves_every_other_lane_unchanged() {
        for run in [0., 16.] {
            let before = gutter(run);
            let after = before.clone().with_coverage_lane(4.);
            assert_eq!(after.coverage, before.width..before.width + 4.);
            assert_eq!(after.width, after.coverage.end);
            assert_eq!(after.diagnostics, before.diagnostics);
            assert_eq!(after.numbers, before.numbers);
            assert_eq!(after.run, before.run);
            assert_eq!(after.change, before.change);
            assert_eq!(after.fold, before.fold);
            assert_eq!(after.hits(true).coverage, after.coverage);
        }
    }

    #[test]
    fn a_zero_coverage_lane_changes_nothing() {
        let before = gutter(16.);
        let after = before.clone().with_coverage_lane(0.);
        assert_eq!(after.width, before.width);
        assert_eq!(after.coverage, before.coverage);
        assert!(after.hits(true).coverage.is_empty());
        assert_eq!(after.hits(true).fold, before.fold);
    }

    #[test]
    fn the_change_hit_extension_does_not_grow_with_the_coverage_lane() {
        let before = gutter(0.);
        let after = before.clone().with_coverage_lane(4.);
        assert_eq!(after.hits(true).change, before.hits(true).change);
        assert_eq!(after.hits(true).breakpoint, before.hits(true).breakpoint);
        assert_eq!(after.hits(true).fold, before.hits(true).fold);
    }
}
