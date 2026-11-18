//! Viewport arithmetic; no document-wide layout or widest-line scan.
use std::ops::Range;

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

#[derive(Debug, Default)]
pub struct Viewport {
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
}
impl Viewport {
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
        let top = if y < self.y {
            y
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
}

/// The map stores only tabs, so ordinary lines need no offset table.
pub fn expand_tabs(text: &str) -> (String, Vec<(usize, usize)>) {
    let mut result = String::with_capacity(text.len());
    let mut tabs = Vec::new();
    let mut column = 0;
    for (byte, ch) in text.char_indices() {
        if ch == '\t' {
            let spaces = 4 - column % 4;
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
        let (expanded, tabs) = expand_tabs("a\tế\tb");
        assert_eq!(expanded, "a   ế   b");
        assert_eq!(display_byte(1, &tabs), 1);
        assert_eq!(display_byte(2, &tabs), 4);
        assert_eq!(display_byte(5, &tabs), 7);
        assert_eq!(display_byte(6, &tabs), 10);
    }
}
