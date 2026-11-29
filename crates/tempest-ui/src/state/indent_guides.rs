//! Bounded indentation queries for logical editor lines.
use std::{cell::Cell, ops::Range};
use tempest_text::Buffer;

const SAMPLE_LINES: usize = 1_000;
const BLANK_LIMIT: usize = 100;
const ACTIVE_LIMIT: usize = 1_000;

fn indentation(buffer: &Buffer, line: usize, tab_width: usize) -> Option<(usize, bool)> {
    let text = buffer.line(line)?;
    let mut columns = 0;
    let mut has_tab = false;
    for byte in text.chunks().flat_map(str::bytes) {
        match byte {
            b' ' => columns += 1,
            b'\t' => {
                has_tab = true;
                columns += tab_width - columns % tab_width;
            }
            b'\n' => break,
            _ => return Some((columns, has_tab)),
        }
    }
    None
}

pub fn unit(editorconfig: Option<usize>, buffer: &Buffer, fallback: usize) -> usize {
    if let Some(unit) = editorconfig {
        return unit.max(1);
    }
    #[cfg(test)]
    SAMPLES.with(|samples| samples.set(samples.get() + 1));
    let steps = [2, 4, 8];
    let mut counts = [0; 3];
    let mut previous = None;
    for line in 0..buffer.line_count().min(SAMPLE_LINES) {
        let Some((columns, has_tab)) = indentation(buffer, line, 1) else {
            continue;
        };
        if has_tab {
            previous = None;
            continue;
        }
        if let Some(previous) = previous
            && let Some(index) = steps
                .iter()
                .position(|&step| step == columns.abs_diff(previous))
        {
            counts[index] += 1;
        }
        previous = Some(columns);
    }
    steps
        .into_iter()
        .zip(counts)
        .rev()
        .filter(|&(_, count)| count > 0)
        .max_by_key(|&(_, count)| count)
        .map_or(fallback.max(1), |(step, _)| step)
}

#[cfg(test)]
thread_local! {
    static SAMPLES: Cell<usize> = const { Cell::new(0) };
}

/// How many times this thread has sampled a buffer for its indent unit.
#[cfg(test)]
pub(crate) fn unit_samples() -> usize {
    SAMPLES.with(Cell::get)
}

/// The detected unit for one painted text version and indentation configuration.
#[derive(Default)]
pub struct UnitCache(Cell<Option<UnitEntry>>);

type UnitEntry = ((u64, u64), Option<usize>, usize, usize);

impl UnitCache {
    pub fn unit(
        &self,
        version: (u64, u64),
        editorconfig: Option<usize>,
        buffer: &Buffer,
        fallback: usize,
    ) -> usize {
        if let Some((cached, config, size, unit)) = self.0.get()
            && (cached, config, size) == (version, editorconfig, fallback)
        {
            return unit;
        }
        let detected = unit(editorconfig, buffer, fallback);
        self.0
            .set(Some((version, editorconfig, fallback, detected)));
        detected
    }
}

fn level(buffer: &Buffer, line: usize, unit: usize, tab_width: usize) -> Option<u32> {
    indentation(buffer, line, tab_width.max(1))
        .map(|(width, _)| u32::try_from(width / unit.max(1)).unwrap_or(u32::MAX))
}

pub fn levels(buffer: &Buffer, lines: Range<usize>, unit: usize, tab_width: usize) -> Vec<u32> {
    let lines = lines.start..lines.end.min(buffer.line_count());
    let mut raw = lines
        .clone()
        .map(|line| level(buffer, line, unit, tab_width))
        .peekable();
    let mut result = Vec::with_capacity(lines.len());
    let mut previous = None;
    while let Some(width) = raw.next() {
        let line = lines.start + result.len();
        if let Some(width) = width {
            previous = Some((line, width));
            result.push(width);
            continue;
        }
        let mut end = line + 1;
        while raw.next_if(Option::is_none).is_some() {
            end += 1;
        }
        let blank_level = if end - line > BLANK_LIMIT {
            0
        } else {
            let scan = |line| level(buffer, line, unit, tab_width).map(|width| (line, width));
            let before = previous.or_else(|| {
                (line.saturating_sub(BLANK_LIMIT)..line)
                    .rev()
                    .find_map(scan)
            });
            let after = match raw.peek() {
                Some(Some(width)) => Some((end, *width)),
                _ => (end..(end + BLANK_LIMIT).min(buffer.line_count())).find_map(scan),
            };
            before
                .zip(after)
                .filter(|&((before, _), (after, _))| after - before - 1 <= BLANK_LIMIT)
                .map_or(0, |((_, before), (_, after))| before.min(after))
        };
        result.resize(result.len() + end - line, blank_level);
    }
    result
}

pub fn active(
    buffer: &Buffer,
    caret_line: usize,
    unit: usize,
    tab_width: usize,
) -> Option<(u32, Range<usize>)> {
    let enclosing = match level(buffer, caret_line, unit, tab_width) {
        Some(level) => level,
        None => *levels(buffer, caret_line..caret_line + 1, unit, tab_width).first()?,
    };
    if enclosing == 0 {
        return None;
    }
    let edge = |lines: &mut dyn Iterator<Item = usize>| {
        let mut last = caret_line;
        let mut blanks = 0;
        for (distance, line) in lines.enumerate() {
            match level(buffer, line, unit, tab_width) {
                Some(width) if width >= enclosing => {
                    last = line;
                    blanks = 0;
                }
                Some(_) => break,
                None => {
                    blanks += 1;
                    if blanks > BLANK_LIMIT {
                        break;
                    }
                }
            }
            if distance + 1 == ACTIVE_LIMIT {
                return None;
            }
        }
        Some(last)
    };
    let first = edge(&mut (0..caret_line).rev())?;
    let last = edge(&mut (caret_line + 1..buffer.line_count()))?;
    Some((enclosing, first..last + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_prefers_editorconfig_then_detection_then_the_setting() {
        let buffer = Buffer::new("a\n  b\n    c\n  d\ne");
        assert_eq!(unit(Some(8), &buffer, 4), 8);
        assert_eq!(unit(None, &buffer, 4), 2);
        let buffer = Buffer::new("a\n     b\nc\n\td");
        assert_eq!(unit(None, &buffer, 4), 4);
    }

    #[test]
    fn two_space_files_are_detected_under_a_four_column_setting() {
        let buffer = Buffer::new("a\n  b\n\n    c\n  d\ne");
        assert_eq!(unit(None, &buffer, 4), 2);
    }

    #[test]
    fn tabs_and_spaces_reach_the_same_level() {
        let buffer = Buffer::new("\t\tx\n        x\n  \t\tx\n   x");
        assert_eq!(levels(&buffer, 0..4, 4, 4), [2, 2, 2, 0]);
    }

    #[test]
    fn blank_lines_take_the_smaller_neighbour_level() {
        let buffer = Buffer::new("\n    x\n  \t\n\n  y\n\n");
        assert_eq!(levels(&buffer, 0..7, 2, 4), [0, 2, 1, 1, 1, 0, 0]);
        assert_eq!(levels(&buffer, 3..4, 2, 4), [1]);
    }

    #[test]
    fn a_blank_run_longer_than_the_scan_bound_has_no_guide() {
        let buffer = Buffer::new(&format!("  x\n{}  y", "\n".repeat(150)));
        assert_eq!(levels(&buffer, 75..76, 2, 4), [0]);
        assert!(
            levels(&buffer, 1..151, 2, 4)
                .iter()
                .all(|&level| level == 0)
        );
    }

    #[test]
    fn the_active_guide_spans_the_callers_block() {
        let buffer = Buffer::new("a\n  outer\n    b\n\n      c\n    d\n\n  e\nf");
        assert_eq!(active(&buffer, 2, 2, 4), Some((2, 2..6)));
        assert_eq!(active(&buffer, 3, 2, 4), Some((2, 2..6)));
        assert_eq!(active(&buffer, 1, 2, 4), Some((1, 1..8)));
        assert_eq!(active(&buffer, 0, 2, 4), None);
    }

    #[test]
    fn the_active_guide_gives_up_at_the_scan_bound() {
        let buffer = Buffer::new(&"  x\n".repeat(3_000));
        assert_eq!(active(&buffer, 1_500, 2, 4), None);
    }
}
