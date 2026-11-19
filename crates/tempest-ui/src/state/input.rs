//! Caret timing takes an elapsed clock supplied by its caller.
use std::time::Duration;

#[derive(Default)]
pub struct CaretBlink {
    last_input: Duration,
}
impl CaretBlink {
    pub fn reset(&mut self, now: Duration) {
        self.last_input = now;
    }
    pub fn visible(&self, now: Duration, pause: Duration, period: Duration) -> bool {
        let elapsed = now.saturating_sub(self.last_input);
        elapsed < pause
            || ((elapsed - pause).as_millis() / (period.as_millis() / 2).max(1)) % 2 == 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn caret_is_solid_while_typing_and_blinks_after_the_pause() {
        let mut blink = CaretBlink::default();
        let pause = Duration::from_millis(500);
        let period = Duration::from_millis(1060);
        let visible =
            |blink: &CaretBlink, ms| blink.visible(Duration::from_millis(ms), pause, period);
        assert!(visible(&blink, 499));
        assert!(!visible(&blink, 500));
        assert!(visible(&blink, 1030));
        blink.reset(Duration::from_millis(1100));
        assert!(visible(&blink, 1599));
        assert!(!visible(&blink, 1600));
    }
}

/// Provisional text belongs to the view. Its preview uses a disposable rope
/// snapshot; document history, syntax and servers never receive those edits.
#[derive(Clone)]
pub struct Composition {
    pub identity: InputIdentity,
    pub version: u64,
    pub before: tempest_text::SelectionSet,
    pub range: std::ops::Range<usize>,
    pub text: String,
    pub selected: std::ops::Range<usize>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputIdentity {
    Document(super::documents::DocumentId),
    LineInput,
}
impl Composition {
    pub fn matches(
        &self,
        identity: InputIdentity,
        version: u64,
        selections: &tempest_text::SelectionSet,
    ) -> bool {
        self.identity == identity && self.version == version && &self.before == selections
    }
    pub fn preview(
        &self,
        buffer: &tempest_text::Buffer,
    ) -> (tempest_text::Buffer, tempest_text::SelectionSet) {
        let mut buffer = buffer.snapshot();
        let mut selections = self.before.clone();
        self.transaction()
            .apply(&mut buffer, &mut selections)
            .expect("validated composition preview");
        (buffer, selections)
    }
    pub fn transaction(&self) -> tempest_text::Transaction {
        use tempest_text::{Change, Selection, SelectionSet, Transaction};
        Transaction::new(
            vec![Change::new(self.range.clone(), &self.text)],
            self.before.clone(),
            SelectionSet {
                selections: vec![Selection {
                    anchor: self.range.start + self.selected.start,
                    head: self.range.start + self.selected.end,
                }],
            },
        )
    }
    pub fn replace(
        buffer: &tempest_text::Buffer,
        selections: &tempest_text::SelectionSet,
        identity: (InputIdentity, u64),
        previous: Option<&Self>,
        range_utf16: Option<std::ops::Range<usize>>,
        text: &str,
        selected_utf16: Option<std::ops::Range<usize>>,
    ) -> Self {
        let (visible, _) = previous
            .map(|p| p.preview(buffer))
            .unwrap_or_else(|| (buffer.snapshot(), selections.clone()));
        let replaced = range_utf16
            .map(|r| visible.utf16_offset_to_byte(r.start)..visible.utf16_offset_to_byte(r.end))
            .unwrap_or_else(|| {
                previous
                    .map(|p| p.range.start..p.range.start + p.text.len())
                    .unwrap_or_else(|| selections.selections[0].range())
            });
        let replaced = replaced.start.min(replaced.end)..replaced.end.max(replaced.start);
        let (range, prefix, suffix) = if let Some(old) = previous {
            let mark = old.range.start..old.range.start + old.text.len();
            let union = mark.start.min(replaced.start)..mark.end.max(replaced.end);
            (
                union.start..union.end - mark.end + old.range.end,
                visible
                    .slice(union.start..replaced.start)
                    .unwrap()
                    .to_string(),
                visible.slice(replaced.end..union.end).unwrap().to_string(),
            )
        } else {
            (replaced, String::new(), String::new())
        };
        let change = tempest_text::Change::new(0..0, text);
        let text = change.text();
        let local = tempest_text::Buffer::new(text);
        let selected = selected_utf16
            .map(|r| local.utf16_offset_to_byte(r.start)..local.utf16_offset_to_byte(r.end))
            .unwrap_or(text.len()..text.len());
        let selected = prefix.len() + selected.start..prefix.len() + selected.end;
        Self {
            identity: identity.0,
            version: identity.1,
            before: selections.clone(),
            range,
            text: format!("{prefix}{text}{suffix}"),
            selected,
        }
    }
}
