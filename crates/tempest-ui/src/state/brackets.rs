//! Bounded byte scans are the text-only fallback for structural movement.
use std::ops::Range;
use tempest_text::Buffer;

pub const SCAN_LIMIT: usize = 100_000;
fn opener(byte: u8) -> Option<u8> {
    match byte {
        b'(' => Some(b')'),
        b'[' => Some(b']'),
        b'{' => Some(b'}'),
        _ => None,
    }
}
fn relevant(byte: u8, braces_only: bool) -> bool {
    !braces_only || matches!(byte, b'{' | b'}')
}
pub fn scan_pair(buffer: &Buffer, byte: usize, braces_only: bool) -> Option<Range<usize>> {
    let mut start = byte.saturating_sub(SCAN_LIMIT);
    let mut end = byte.saturating_add(SCAN_LIMIT).min(buffer.len_bytes());
    while !buffer.is_char_boundary(start) {
        start += 1;
    }
    while !buffer.is_char_boundary(end) {
        end -= 1;
    }
    let text = buffer.slice(start..end).ok()?.to_string();
    let bytes = text.as_bytes();
    let position = byte.checked_sub(start)?;
    let forward = |at: usize| {
        let mut stack = vec![opener(*bytes.get(at)?)?];
        for (index, &ch) in bytes.iter().enumerate().skip(at + 1) {
            if !relevant(ch, braces_only) {
                continue;
            }
            if let Some(close) = opener(ch) {
                stack.push(close);
            } else if matches!(ch, b')' | b']' | b'}') {
                if stack.pop() != Some(ch) {
                    return None;
                }
                if stack.is_empty() {
                    return Some(start + at..start + index + 1);
                }
            }
        }
        None
    };
    if bytes
        .get(position)
        .is_some_and(|b| opener(*b).is_some() && relevant(*b, braces_only))
    {
        return forward(position);
    }
    let is_close = |at: usize| {
        bytes
            .get(at)
            .is_some_and(|b| matches!(b, b')' | b']' | b'}') && relevant(*b, braces_only))
    };
    let touching_close = if is_close(position) {
        Some(position)
    } else {
        position.checked_sub(1).filter(|at| is_close(*at))
    };
    let target = touching_close.map_or(position, |at| at + 1);
    let mut stack = Vec::new();
    for at in (0..target.min(bytes.len())).rev() {
        let ch = bytes[at];
        if !relevant(ch, braces_only) {
            continue;
        }
        if matches!(ch, b')' | b']' | b'}') {
            stack.push(ch);
        } else if let Some(close) = opener(ch) {
            if stack.is_empty() {
                return forward(at);
            }
            if stack.pop() != Some(close) {
                return None;
            }
            if stack.is_empty() && touching_close.is_some() {
                return Some(start + at..start + target);
            }
        }
    }
    None
}

/// Walk past balanced siblings before the known opener, then verify the enclosing pair.
pub fn scan_enclosing_pair(
    buffer: &Buffer,
    inner: Range<usize>,
    braces_only: bool,
) -> Option<Range<usize>> {
    if inner.is_empty() || inner.end > buffer.len_bytes() {
        return None;
    }
    let mut start = inner.start.saturating_sub(SCAN_LIMIT);
    while !buffer.is_char_boundary(start) {
        start += 1;
    }
    let text = buffer.slice(start..inner.start).ok()?.to_string();
    let mut stack = Vec::new();
    for (offset, ch) in text.bytes().enumerate().rev() {
        if !relevant(ch, braces_only) {
            continue;
        }
        if matches!(ch, b')' | b']' | b'}') {
            stack.push(ch);
        } else if let Some(close) = opener(ch) {
            match stack.pop() {
                None => {
                    return scan_pair(buffer, start + offset, braces_only)
                        .filter(|pair| inner.end < pair.end);
                }
                Some(found) if found != close => return None,
                _ => {}
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enclosing_pair_skips_siblings_and_respects_braces_only() {
        for (source, inner, outer, braces_only) in [
            ("{ {a}{b} }", "{b}", "{ {a}{b} }", true),
            ("f(){ g(){ } }", "{ }", "{ g(){ } }", true),
            ("const v = `${g((a))}`;", "(a)", "((a))", false),
            ("{ f([{a: 1}]); }", "{a: 1}", "{ f([{a: 1}]); }", true),
            ("{ f([{a: 1}]); }", "{a: 1}", "[{a: 1}]", false),
        ] {
            let inner_start = source.find(inner).unwrap();
            let outer_start = source.find(outer).unwrap();
            assert_eq!(
                scan_enclosing_pair(
                    &Buffer::new(source),
                    inner_start..inner_start + inner.len(),
                    braces_only,
                ),
                Some(outer_start..outer_start + outer.len()),
                "{source}"
            );
        }
        let outermost = "{ {a}{b} }";
        assert_eq!(
            scan_enclosing_pair(&Buffer::new(outermost), 0..outermost.len(), true),
            None
        );
    }

    #[test]
    fn an_unbalanced_outer_pair_is_not_a_target() {
        for source in ["{[a]", "[a]}", "{([a]}"] {
            let start = source.find('[').unwrap();
            assert_eq!(
                scan_enclosing_pair(&Buffer::new(source), start..start + 3, false),
                None,
                "{source}"
            );
        }
    }

    #[test]
    fn enclosing_pairs_outside_the_scan_limit_are_not_targets() {
        let padding = "é".repeat(SCAN_LIMIT / 2 + 1);
        for source in [format!("{{{padding}{{x}}}}"), format!("{{{{x}}{padding}}}")] {
            let start = source.find("{x}").unwrap();
            assert_eq!(
                scan_enclosing_pair(&Buffer::new(&source), start..start + 3, true),
                None
            );
        }
    }
}
