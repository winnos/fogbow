//! Incremental boundaries for streamed Markdown rows.

use crate::state::markdown::{self, Document, INPUT_LIMIT};

#[derive(Clone, Default)]
pub(super) struct Segmenter {
    fence: Option<Fence>,
    line_start: usize,
    after_cr: bool,
}

#[derive(Clone)]
struct Fence {
    marker: u8,
    length: usize,
}

impl Segmenter {
    /// Append complete and partial lines without rescanning earlier lines.
    pub(super) fn append(&mut self, tail: &mut String, delta: &str) -> Vec<String> {
        let mut settled = Vec::new();
        for part in delta.split_inclusive(['\r', '\n']) {
            if self.after_cr && part != "\n" {
                self.end_line(tail, &mut settled);
            }
            tail.push_str(part);
            self.after_cr = part.ends_with('\r');
            if part.ends_with('\n') {
                self.end_line(tail, &mut settled);
            }
        }
        settled
    }

    fn end_line(&mut self, tail: &mut String, settled: &mut Vec<String>) {
        let line = tail[self.line_start..].trim_end_matches(['\r', '\n']);
        if self.fence.is_none() && line.trim_matches([' ', '\t']).is_empty() {
            settled.push(std::mem::take(tail));
        } else {
            self.inspect_fence(line);
        }
        self.line_start = tail.len();
    }

    fn inspect_fence(&mut self, line: &str) {
        let trimmed = line.trim_start_matches(' ');
        if line.len() - trimmed.len() > 3 {
            return;
        }
        let Some(marker @ (b'`' | b'~')) = trimmed.bytes().next() else {
            return;
        };
        let length = trimmed.bytes().take_while(|byte| *byte == marker).count();
        let suffix = &trimmed[length..];
        if let Some(fence) = &self.fence {
            if marker == fence.marker
                && length >= fence.length
                && suffix.trim_matches([' ', '\t']).is_empty()
            {
                self.fence = None;
            }
        } else if length >= 3 && (marker != b'`' || !suffix.contains('`')) {
            self.fence = Some(Fence { marker, length });
        }
    }
}

/// Submit a colored tail to the shared parser. Keep the newest future for the
/// current view. A new submission replaces a queued tail from the same caller.
pub fn parse_tail(text: String) -> impl Future<Output = Option<Document>> + Send + 'static {
    parse_tail_for(0, text)
}

pub(crate) fn parse_tail_for(
    owner: u64,
    text: String,
) -> impl Future<Output = Option<Document>> + Send + 'static {
    let parsed = (text.len() <= INPUT_LIMIT).then(|| markdown::parse_agent_tail(owner, text));
    async move { parsed?.await }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;
    use tempest_agent::{event::AgentEvent, preset::AgentId};

    use super::*;
    use crate::state::agent_chat::transcript::{Content, Session};

    const REPLY: &str =
        "Before\r\n \t\r\n  ~~~~rust\r\nfn main() {}\r\n\r\n~~~\r\n~~~~\r\n\r\nAfter đ";

    fn rows(session: &Session) -> Vec<(&str, bool)> {
        session
            .items()
            .iter()
            .filter_map(|item| match &item.content {
                Content::Markdown { text, plain } => Some((text.as_str(), *plain)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn segmentation_preserves_every_byte_and_keeps_blank_lines_inside_a_fence() {
        let mut session = Session::new(AgentId::Claude);
        let change = session.apply(AgentEvent::TextDelta(REPLY.into()));
        let rows = rows(&session);
        assert_eq!(change.appended, 0..3);
        assert_eq!(
            rows.iter().map(|(text, _)| *text).collect::<String>(),
            REPLY
        );
        assert_eq!(rows[0], ("Before\r\n \t\r\n", false));
        assert_eq!(
            rows[1],
            (
                "  ~~~~rust\r\nfn main() {}\r\n\r\n~~~\r\n~~~~\r\n\r\n",
                false
            )
        );
        assert_eq!(rows[2], ("After đ", false));
    }

    #[test]
    fn character_streaming_matches_a_single_delta_and_only_updates_the_tail() {
        let mut whole = Session::new(AgentId::Claude);
        whole.apply(AgentEvent::TextDelta(REPLY.into()));
        let mut streamed = Session::new(AgentId::Claude);
        for ch in REPLY.chars() {
            let previous_count = streamed.items().len();
            let change = streamed.apply(AgentEvent::TextDelta(ch.to_string()));
            assert!(
                change
                    .updated
                    .iter()
                    .all(|index| index + 1 == previous_count)
            );
        }
        assert_eq!(rows(&streamed), rows(&whole));
        let change = streamed.apply(AgentEvent::TextDelta("\n\nMore".into()));
        assert_eq!(change.updated, [2]);
        assert_eq!(change.appended, 3..4);
    }

    #[test]
    fn a_protocol_break_resets_even_an_unclosed_fence() {
        let mut session = Session::new(AgentId::Gemini);
        session.apply(AgentEvent::TextDelta("```rust\n\n".into()));
        assert_eq!(session.open_tail(), Some(0));
        assert_eq!(
            session
                .apply(AgentEvent::TextDelta("in fence".into()))
                .updated,
            [0]
        );
        session.apply(AgentEvent::TextBreak);
        assert_eq!(session.open_tail(), None);
        let change = session.apply(AgentEvent::TextDelta("After\n\nNext".into()));
        assert!(change.updated.is_empty());
        assert_eq!(change.appended, 1..3);
        assert_eq!(rows(&session)[1..], [("After\n\n", false), ("Next", false)]);
    }

    #[test]
    fn a_30_kb_fence_stays_intact_and_skips_the_parser() {
        let source = format!("```rust\n{}\n```\n\n", "x".repeat(30_000));
        let mut session = Session::new(AgentId::Claude);
        session.apply(AgentEvent::TextDelta(source.clone()));
        assert_eq!(rows(&session), [(source.as_str(), true)]);
        assert_eq!(block_on(parse_tail(source)), None);
    }

    #[test]
    fn a_15_kb_rust_fence_streamed_in_small_deltas_is_still_colored() {
        let source = format!("```rust\n{}```", "let answer = 42;\n".repeat(880));
        assert!((14_950..15_050).contains(&source.len()));
        let mut session = Session::new(AgentId::Claude);
        let mut start = 0;
        for length in (1..=5).cycle() {
            let end = (start + length).min(source.len());
            session.apply(AgentEvent::TextDelta(source[start..end].into()));
            start = end;
            if start == source.len() {
                break;
            }
        }
        assert_eq!(rows(&session), [(source.as_str(), false)]);
        let document = block_on(parse_tail(source)).unwrap();
        assert!(!document.truncated);
        assert!(
            matches!(document.blocks.as_slice(), [markdown::Block::Code { spans, .. }] if !spans.is_empty())
        );
    }
}
