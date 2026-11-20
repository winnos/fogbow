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
