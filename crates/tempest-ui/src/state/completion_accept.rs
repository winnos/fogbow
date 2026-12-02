//! Pure completion acceptance: checked mirrored ranges and one undo transaction.
use super::{
    completion::{
        self, Additional, ItemIdentity, ItemPayload, ItemRanges, List, MainEdit, ResolvedAnswer,
    },
    documents::Document,
    lsp::edits_conflict,
    snippet,
};
use std::{ops::Range, sync::Arc};
use tempest_text::{Buffer, Change, Selection, SelectionSet, Transaction};

#[derive(Clone, Debug)]
pub struct AcceptItem {
    pub identity: ItemIdentity,
    pub payload: Arc<ItemPayload>,
    pub ranges: ItemRanges,
    pub request_version: u64,
    pub request_caret: usize,
    pub word_start: usize,
}
impl AcceptItem {
    pub fn from_list(list: &List, index: u32) -> Option<Self> {
        Some(Self {
            identity: ItemIdentity {
                list: list.id,
                index,
            },
            payload: Arc::new(list.payload.get(index as usize)?.clone()),
            ranges: list.ranges.get(index as usize)?.clone(),
            request_version: list.request_version,
            request_caret: list.origin_caret,
            word_start: list.word_start,
        })
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Warning {
    InvalidMainEdit,
    AdditionalEditsRejected,
    MirrorLimit,
    SkippedCaret,
}
impl Warning {
    pub fn message(self) -> &'static str {
        match self {
            Self::InvalidMainEdit => "invalid completion main edit; using the word range",
            Self::AdditionalEditsRejected => "completion additional edits rejected as one set",
            Self::MirrorLimit => {
                "completion snippet exceeds the selection limit; inserting text without a session"
            }
            Self::SkippedCaret => {
                "completion skipped a caret; inserting snippet defaults without a session"
            }
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    MissingBuffer,
    ReadOnly,
    InvalidSelections,
    InvalidRange,
}
pub struct AcceptPlan {
    pub transaction: Transaction,
    pub edit_participants: Vec<Option<usize>>,
    pub selections_after: SelectionSet,
    pub stops: Option<Vec<Vec<Range<usize>>>>,
    pub pair_positions: Vec<usize>,
    pub warnings: Vec<Warning>,
}
fn valid_range(buffer: &Buffer, range: &Range<usize>) -> bool {
    range.start <= range.end
        && range.end <= buffer.len_bytes()
        && completion::grapheme_boundary(buffer, range.start)
        && completion::grapheme_boundary(buffer, range.end)
}
fn main_range(
    doc: &Document,
    buffer: &Buffer,
    item: &AcceptItem,
    caret: usize,
) -> Result<Range<usize>, Refusal> {
    let mapped = match &item.ranges.main {
        MainEdit::Range(range) => doc.completion.log.map(range.clone(), item.request_version),
        MainEdit::Default { .. } => None,
    };
    if let Some(mut range) = mapped {
        if doc
            .completion
            .log
            .map_end(item.request_caret, item.request_version)
            == Some(range.end)
        {
            range.end = range.end.max(caret);
        }
        if range.start <= caret && caret <= range.end && valid_range(buffer, &range) {
            return Ok(range);
        }
    }
    let range = item.word_start..caret;
    if !valid_range(buffer, &range) {
        return Err(Refusal::InvalidRange);
    }
    Ok(range)
}
fn inserted_text(item: &AcceptItem, resolved: Option<&ResolvedAnswer>) -> (String, bool) {
    let resolved_text = resolved.and_then(|answer| answer.text.as_ref());
    let snippet = resolved_text.map_or(item.payload.snippet, |(_, snippet)| *snippet);
    let insert = resolved_text.map_or(item.payload.insert.as_str(), |(text, _)| text.as_str());
    let text = resolved
        .and_then(|answer| answer.edit_text.as_deref())
        .or_else(|| {
            if snippet && resolved_text.is_some() {
                Some(insert)
            } else {
                item.payload.edit_text.as_deref()
            }
        })
        .unwrap_or(insert);
    (text.replace("\r\n", "\n"), snippet)
}
fn map_position(byte: usize, changes: &[Change], right: bool) -> Option<usize> {
    let mut delta = 0isize;
    for change in changes {
        if change.range.end < byte
            || (change.range.end == byte && (!change.range.is_empty() || right))
        {
            delta += change.text().len() as isize - change.range.len() as isize;
        } else if change.range.start <= byte && byte < change.range.end {
            return change.range.start.checked_add_signed(delta);
        } else {
            break;
        }
    }
    byte.checked_add_signed(delta)
}
pub(crate) fn map_selection(
    selection: Selection,
    changes: &[Change],
    caret_right: bool,
) -> Option<Selection> {
    let range = selection.range();
    let start = map_position(range.start, changes, !range.is_empty() || caret_right)?;
    let end = if selection.is_empty() {
        start
    } else {
        map_position(range.end, changes, false)?
    };
    Some(if selection.head < selection.anchor {
        Selection {
            anchor: end,
            head: start,
        }
    } else {
        Selection {
            anchor: start,
            head: end,
        }
    })
}
pub fn plan(
    doc: &Document,
    item: &AcceptItem,
    resolved: Option<&ResolvedAnswer>,
    pairs_on: bool,
) -> Result<AcceptPlan, Refusal> {
    if doc.read_only_reason.is_some() {
        return Err(Refusal::ReadOnly);
    }
    let buffer = doc.buffer.as_ref().ok_or(Refusal::MissingBuffer)?;
    let selections = &doc.selections;
    if selections.selections.is_empty() || selections.selections.len() > SelectionSet::MAX {
        return Err(Refusal::InvalidSelections);
    }
    let caret = selections.selections[0].head;
    if !completion::grapheme_boundary(buffer, caret) {
        return Err(Refusal::InvalidRange);
    }
    let primary = main_range(doc, buffer, item, caret)?;
    let before = caret
        .checked_sub(primary.start)
        .ok_or(Refusal::InvalidRange)?;
    let after = primary
        .end
        .checked_sub(caret)
        .ok_or(Refusal::InvalidRange)?;
    let replaced = buffer
        .slice(primary.clone())
        .map_err(|_| Refusal::InvalidRange)?
        .to_string();
    let mut participants = vec![(0, primary)];
    for (index, selection) in selections
        .in_document_order()
        .filter(|(index, _)| *index != 0)
    {
        if !selection.is_empty() {
            continue;
        }
        let Some(start) = selection.head.checked_sub(before) else {
            continue;
        };
        let Some(end) = selection.head.checked_add(after) else {
            continue;
        };
        let range = start..end;
        if !valid_range(buffer, &range)
            || !buffer
                .slice(range.clone())
                .is_ok_and(|text| text.to_string() == replaced)
            || participants
                .iter()
                .any(|(_, other)| edits_conflict(&range, other))
        {
            continue;
        }
        participants.push((index, range));
    }
    let mut warnings = Vec::new();
    if matches!(item.ranges.main, MainEdit::Default { invalid: true }) {
        warnings.push(Warning::InvalidMainEdit);
    }
    let (mut raw, mut snippet) = inserted_text(item, resolved);
    if snippet
        && matches!(
            doc.path
                .extension()
                .and_then(|extension| extension.to_str()),
            Some("tsx" | "jsx")
        )
        && raw
            .strip_prefix(item.payload.label.as_str())
            .is_some_and(|rest| rest.starts_with('('))
        && completion::word_start(buffer, caret).is_some_and(|word| {
            [1, 2].into_iter().any(|width| {
                word.checked_sub(width)
                    .and_then(|start| buffer.slice(start..word).ok())
                    .is_some_and(|prefix| matches!(prefix.to_string().as_str(), "<" | "</"))
            })
        })
    {
        raw = item.payload.label.clone();
        snippet = false;
    }
    let parsed = snippet.then(|| snippet::parse(&raw));
    let text = parsed
        .as_ref()
        .map_or(raw.as_str(), |parsed| parsed.text.as_str());
    let (additional, version) = resolved
        .map_or((&item.ranges.additional, item.ranges.version), |answer| {
            (&answer.additional, answer.version)
        });
    let additional = match additional {
        Additional::Valid(edits) => edits
            .iter()
            .map(|(range, text)| {
                let range = doc.completion.log.map(range.clone(), version)?;
                (valid_range(buffer, &range)
                    && !participants
                        .iter()
                        .any(|(_, main)| edits_conflict(&range, main)))
                .then(|| (range, text.clone()))
            })
            .collect::<Option<Vec<_>>>(),
        Additional::Rejected(_) => None,
    };
    let additional = additional.filter(|edits| {
        !edits.iter().enumerate().any(|(index, (range, _))| {
            edits[..index]
                .iter()
                .any(|(other, _)| edits_conflict(range, other))
        })
    });
    let additional = match additional {
        Some(edits) => edits,
        None => {
            warnings.push(Warning::AdditionalEditsRejected);
            Vec::new()
        }
    };
    let mut changes: Vec<_> = participants
        .iter()
        .map(|(index, range)| (Change::new(range.clone(), text), Some(*index)))
        .chain(
            additional
                .into_iter()
                .map(|(range, text)| (Change::new(range, text), None)),
        )
        .collect();
    changes.sort_by_key(|(change, _)| (change.range.start, change.range.end));
    let mut starts = vec![None; selections.selections.len()];
    let (mut old_cursor, mut new_cursor) = (0, 0);
    for (change, index) in &changes {
        let start = new_cursor + (change.range.start - old_cursor);
        if let Some(index) = index {
            starts[*index] = Some(start);
        }
        old_cursor = change.range.end;
        new_cursor = start + change.text().len();
    }
    let (changes, edit_participants): (Vec<_>, Vec<_>) = changes.into_iter().unzip();
    let mut stops = parsed
        .as_ref()
        .filter(|parsed| !parsed.stops.is_empty())
        .and_then(|parsed| {
            if participants.len() < selections.selections.len() {
                warnings.push(Warning::SkippedCaret);
                return None;
            }
            if parsed
                .stops
                .iter()
                .any(|stop| stop.ranges.len() * participants.len() > SelectionSet::MAX)
            {
                warnings.push(Warning::MirrorLimit);
                return None;
            }
            (parsed.stops.len() > 1).then(|| {
                parsed
                    .stops
                    .iter()
                    .map(|stop| {
                        participants
                            .iter()
                            .flat_map(|(index, _)| {
                                let start = starts[*index].unwrap();
                                stop.ranges
                                    .iter()
                                    .map(move |range| start + range.start..start + range.end)
                            })
                            .collect::<Vec<_>>()
                    })
                    .collect::<Vec<_>>()
            })
        });
    let final_caret = parsed
        .as_ref()
        .and_then(|parsed| parsed.stops.last()?.ranges.first())
        .map_or(text.len(), |range| range.start);
    let mut selections_after = SelectionSet {
        selections: Vec::new(),
    };
    if let Some(first) = stops.as_ref().and_then(|stops| stops.first()) {
        selections_after
            .selections
            .extend(first.iter().map(|range| Selection {
                anchor: range.start,
                head: range.end,
            }));
        selections_after.normalize();
        // Merged selections cannot start a mirror-complete session.
        if selections_after.selections.len() != first.len() {
            stops = None;
        }
    }
    if stops.is_none() {
        selections_after.selections.clear();
        selections_after.selections.extend(
            participants
                .iter()
                .map(|(index, _)| Selection::caret(starts[*index].unwrap() + final_caret)),
        );
        if participants.len() < selections.selections.len() {
            let mut mirrors = doc
                .snippet
                .as_ref()
                .filter(|session| session.mirror_complete(selections))
                .into_iter()
                .flat_map(|session| session.active_ranges_in_document_order());
            for (index, selection) in selections.in_document_order() {
                let mirror = mirrors.next();
                if starts[index].is_some() {
                    continue;
                }
                // A retained caret at the end of a nonempty mirror stays
                // before an insertion at the edge, just as a selection end does.
                let caret_right =
                    !mirror.is_some_and(|range| !range.is_empty() && selection.head == range.end);
                selections_after.selections.push(
                    map_selection(selection, &changes, caret_right).ok_or(Refusal::InvalidRange)?,
                );
            }
        }
        selections_after.normalize();
    }
    let transaction = Transaction::new(changes, selections.clone(), selections_after.clone());
    let mut staged = buffer.snapshot();
    transaction
        .apply(&mut staged, &mut selections.clone())
        .map_err(|_| Refusal::InvalidRange)?;
    if selections_after
        .selections
        .iter()
        .any(|selection| !valid_range(&staged, &selection.range()))
        || stops.as_ref().is_some_and(|stops| {
            stops
                .iter()
                .flatten()
                .any(|range| !valid_range(&staged, range))
        })
    {
        return Err(Refusal::InvalidRange);
    }
    let mut pair_positions = Vec::new();
    if pairs_on && let Some(first) = parsed.as_ref().and_then(|parsed| parsed.stops.first()) {
        let fallback = final_caret..final_caret;
        let ranges = if stops.is_some() {
            first.ranges.as_slice()
        } else {
            std::slice::from_ref(&fallback)
        };
        for (index, _) in &participants {
            for range in ranges {
                if range.is_empty()
                    && range.start > 0
                    && range.start < text.len()
                    && matches!(
                        text.get(range.start - 1..range.start + 1),
                        Some("()" | "[]" | "{}")
                    )
                {
                    pair_positions.push(starts[*index].unwrap() + range.start);
                }
            }
        }
    }
    Ok(AcceptPlan {
        transaction,
        edit_participants,
        selections_after,
        stops,
        pair_positions,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::super::{
        completion::{
            AdditionalReason,
            tests::{document, edit, payload, showing},
        },
        documents::DocumentEdit,
    };
    use super::*;
    use std::time::Duration;
    use tempest_text::EditKind;
    fn accept_item(doc: &mut Document, text: &str, snippet: bool) -> AcceptItem {
        let caret = doc.selections.selections[0].head;
        let start = completion::word_start(doc.buffer.as_ref().unwrap(), caret).unwrap();
        let mut value = payload("format");
        value.insert = text.into();
        value.snippet = snippet;
        showing(doc, vec![value], start);
        AcceptItem::from_list(doc.completion.showing.as_ref().unwrap(), 0).unwrap()
    }
    fn accept(
        doc: &mut Document,
        item: &AcceptItem,
        resolved: Option<&ResolvedAnswer>,
    ) -> AcceptPlan {
        let plan = plan(doc, item, resolved, true).unwrap();
        doc.apply(&plan.transaction, EditKind::Isolated, Duration::ZERO)
            .unwrap();
        plan
    }
    fn text(doc: &Document) -> String {
        doc.buffer.as_ref().unwrap().to_string()
    }
    fn resolved(doc: &Document, item: &AcceptItem) -> ResolvedAnswer {
        ResolvedAnswer {
            version: doc.version,
            identity: item.identity,
            text: None,
            detail: None,
            documentation: None,
            edit_text: None,
            edit_range: None,
            additional: Additional::Valid(vec![]),
        }
    }
    #[test]
    fn a_plain_item_replaces_the_typed_word() {
        let mut doc = document("let x = fo");
        let item = accept_item(&mut doc, "format", false);
        accept(&mut doc, &item, None);
        assert_eq!(text(&doc), "let x = format");
        assert_eq!(doc.selections, SelectionSet::caret(14));
    }
    #[test]
    fn the_mapped_server_range_is_extended_to_the_caret() {
        let mut doc = document("@fo");
        let mut item = accept_item(&mut doc, "format", false);
        item.ranges.main = MainEdit::Range(0..3);
        edit(&mut doc, 3..3, "o");
        accept(&mut doc, &item, None);
        assert_eq!(text(&doc), "format");
        let mut doc = document("fo");
        let mut item = accept_item(&mut doc, "format", false);
        item.ranges.main = MainEdit::Range(0..2);
        doc.selections = SelectionSet::caret(1);
        accept(&mut doc, &item, None);
        assert_eq!(text(&doc), "format");
    }
    #[test]
    fn an_unmappable_range_falls_back_to_the_word() {
        let mut doc = document("fo");
        let mut item = accept_item(&mut doc, "format", false);
        item.ranges.main = MainEdit::Range(0..2);
        edit(&mut doc, 0..2, "fox");
        accept(&mut doc, &item, None);
        assert_eq!(text(&doc), "format");
    }
    #[test]
    fn the_resolved_edit_range_never_replaces_the_list_range() {
        let mut doc = document("fo suffix");
        doc.selections = SelectionSet::caret(2);
        let mut item = accept_item(&mut doc, "format", false);
        item.ranges.main = MainEdit::Range(0..2);
        let mut answer = resolved(&doc, &item);
        answer.edit_range = Some(0..9);
        answer.edit_text = Some("DONE".into());
        accept(&mut doc, &item, Some(&answer));
        assert_eq!(text(&doc), "DONE suffix");
    }
    #[test]
    fn a_snippet_inserts_its_text_and_selects_the_first_stop() {
        let mut doc = document("fo");
        let item = accept_item(&mut doc, "f(${1:x}, ${2:y})$0", true);
        let plan = accept(&mut doc, &item, None);
        assert_eq!(text(&doc), "f(x, y)");
        assert_eq!(doc.selections.selections[0].range(), 2..3);
        assert_eq!(plan.stops, Some(vec![vec![2..3], vec![5..6], vec![7..7]]));
    }
    #[test]
    fn jsx_tag_names_insert_plain_labels_and_keep_imports_in_one_transaction() {
        const IMPORT: &str = "import { Card } from './format';\n";
        for (extension, source, insert, snippet, plain_tag) in [
            ("tsx", "\n<Ca", "Card(${1:props})$0", true, true),
            ("tsx", "\n</Ca", "Card(${1:props})$0", true, true),
            ("jsx", "\n<Ca", "Card(${1:props})$0", true, true),
            ("jsx", "\n</Ca", "Card(${1:props})$0", true, true),
            ("tsx", "\nCa", "Card(${1:props})$0", true, false),
            ("ts", "\n<Ca", "Card(${1:props})$0", true, false),
            ("js", "\n<Ca", "Card(${1:props})$0", true, false),
            ("tsx", "\n< Ca", "Card(${1:props})$0", true, false),
            ("tsx", "\n</ Ca", "Card(${1:props})$0", true, false),
            ("tsx", "\n<Ca", "Other(${1:props})$0", true, false),
            ("tsx", "\n<Ca", "Card(props)", false, false),
        ] {
            for resolve in [false, true] {
                let mut doc = document(source);
                doc.path.set_extension(extension);
                let mut value = payload("Card");
                value.insert = if resolve { "Card" } else { insert }.into();
                value.snippet = snippet && !resolve;
                let start = source.len() - 2;
                showing(&mut doc, vec![value], start);
                let mut item =
                    AcceptItem::from_list(doc.completion.showing.as_ref().unwrap(), 0).unwrap();
                item.ranges.additional = Additional::Valid(vec![(0..0, IMPORT.into())]);
                let mut answer = resolved(&doc, &item);
                answer.text = Some((insert.into(), snippet));
                answer.additional = item.ranges.additional.clone();
                let plan = accept(&mut doc, &item, resolve.then_some(&answer));
                let inserted = if plain_tag {
                    "Card".into()
                } else if snippet {
                    snippet::parse(insert).text
                } else {
                    insert.into()
                };
                assert_eq!(
                    text(&doc),
                    format!("{IMPORT}{}{inserted}", &source[..start]),
                    "{extension} {source:?}, resolve={resolve}"
                );
                assert_eq!(plan.stops.is_none(), plain_tag || !snippet);
                assert_eq!(plan.transaction.changes.len(), 2);
                assert!(plan.warnings.is_empty());
                doc.apply(DocumentEdit::Undo, EditKind::Isolated, Duration::ZERO)
                    .unwrap();
                assert_eq!(text(&doc), source, "undo includes the import");
            }
        }
    }
    #[test]
    fn an_import_before_the_call_shifts_the_snippet_stops() {
        let mut doc = document("\nfo");
        let item = accept_item(&mut doc, "f(${1:x})$0", true);
        let mut answer = resolved(&doc, &item);
        answer.additional = Additional::Valid(vec![(0..0, "import x;\n".into())]);
        let plan = accept(&mut doc, &item, Some(&answer));
        assert_eq!(text(&doc), "import x;\n\nf(x)");
        assert_eq!(doc.selections.selections[0].range(), 13..14);
        assert_eq!(plan.stops, Some(vec![vec![13..14], vec![15..15]]));
    }
    #[test]
    fn a_valid_import_set_joins_the_transaction() {
        let mut doc = document("\nfo");
        let mut item = accept_item(&mut doc, "format", false);
        item.ranges.additional = Additional::Valid(vec![(0..0, "import x;\n".into())]);
        let plan = accept(&mut doc, &item, None);
        assert_eq!(plan.transaction.changes.len(), 2);
        assert_eq!(text(&doc), "import x;\n\nformat");
        doc.apply(DocumentEdit::Undo, EditKind::Isolated, Duration::ZERO)
            .unwrap();
        assert_eq!(text(&doc), "\nfo");
    }
    #[test]
    fn an_import_touching_a_mirrored_range_drops_the_whole_set() {
        let mut doc = document(" fo\nfo");
        doc.selections = SelectionSet {
            selections: vec![Selection::caret(3), Selection::caret(6)],
        };
        let mut item = accept_item(&mut doc, "X", false);
        item.ranges.additional =
            Additional::Valid(vec![(0..0, "safe\n".into()), (4..4, "bad".into())]);
        let plan = accept(&mut doc, &item, None);
        assert_eq!(text(&doc), " X\nX");
        assert_eq!(plan.warnings, vec![Warning::AdditionalEditsRejected]);
        assert_eq!(plan.transaction.changes.len(), 2);
        let mut doc = document("fo");
        let mut item = accept_item(&mut doc, "X", false);
        item.ranges.additional = Additional::Rejected(AdditionalReason::InvalidRange);
        let plan = accept(&mut doc, &item, None);
        assert_eq!(plan.warnings, vec![Warning::AdditionalEditsRejected]);
    }
    #[test]
    fn only_empty_secondary_carets_with_equal_text_participate() {
        let mut doc = document("fo bar fo fo");
        doc.selections = SelectionSet {
            selections: vec![
                Selection::caret(2),
                Selection::caret(6),
                Selection::caret(9),
                Selection {
                    anchor: 10,
                    head: 12,
                },
            ],
        };
        let item = accept_item(&mut doc, "format", false);
        accept(&mut doc, &item, None);
        assert_eq!(text(&doc), "format bar format fo");
        assert_eq!(
            doc.selections.selections[3],
            Selection {
                anchor: 18,
                head: 20
            }
        );
    }
    #[test]
    fn a_caret_at_the_document_start_or_end_is_checked_without_overflow() {
        let mut doc = document("abc abc");
        doc.selections = SelectionSet {
            selections: vec![
                Selection::caret(2),
                Selection::caret(0),
                Selection::caret(7),
            ],
        };
        let mut item = accept_item(&mut doc, "X", false);
        item.ranges.main = MainEdit::Range(0..3);
        accept(&mut doc, &item, None);
        assert_eq!(text(&doc), "X abc");
        assert_eq!(
            doc.selections
                .selections
                .iter()
                .map(|s| s.head)
                .collect::<Vec<_>>(),
            [1, 0, 5]
        );
    }
    #[test]
    fn overlapping_candidates_skip_the_later_caret() {
        let mut doc = document("aaaaaa");
        doc.selections = SelectionSet {
            selections: vec![
                Selection::caret(6),
                Selection::caret(2),
                Selection::caret(3),
            ],
        };
        let mut item = accept_item(&mut doc, "X", false);
        item.ranges.main = MainEdit::Range(4..6);
        accept(&mut doc, &item, None);
        assert_eq!(text(&doc), "XaaX");
        assert_eq!(
            doc.selections
                .selections
                .iter()
                .map(|s| s.head)
                .collect::<Vec<_>>(),
            [4, 1, 2]
        );
    }
    #[test]
    fn a_skipped_caret_keeps_its_mapped_position() {
        let mut doc = document("fo bar");
        doc.selections = SelectionSet {
            selections: vec![Selection::caret(2), Selection::caret(6)],
        };
        let item = accept_item(&mut doc, "format", false);
        accept(&mut doc, &item, None);
        assert_eq!(text(&doc), "format bar");
        assert_eq!(doc.selections.selections[1].head, 10);
    }
    #[test]
    fn a_skipped_caret_logs_why_the_snippet_session_cannot_start() {
        use super::super::completion::ResolveState;

        let mut doc = document("fo bar");
        doc.selections = SelectionSet {
            selections: vec![Selection::caret(2), Selection::caret(6)],
        };
        let item = accept_item(&mut doc, "format(${1:value})$0", true);
        doc.hold_pending_accept(item, ResolveState::NotRequested, Duration::ZERO, true)
            .unwrap();
        let accepted = doc.drain_pending_accept(Duration::ZERO).unwrap();
        assert_eq!(text(&doc), "format(value) bar");
        assert_eq!(doc.selections.selections[0], Selection::caret(13));
        assert_eq!(doc.selections.selections[1], Selection::caret(17));
        assert_eq!(doc.completion.accept_logs, 1);
        assert_eq!(accepted.warnings, [Warning::SkippedCaret]);
        assert!(doc.snippet.is_none());
    }
    #[test]
    fn skipped_caret_takes_precedence_when_the_snippet_exceeds_the_mirror_limit() {
        use super::super::completion::ResolveState;

        let mut doc = document("fo bar");
        doc.selections = SelectionSet {
            selections: vec![Selection::caret(2), Selection::caret(6)],
        };
        let snippet = format!("${{1:x}}{}$0", "$1".repeat(999));
        let item = accept_item(&mut doc, &snippet, true);
        doc.hold_pending_accept(item, ResolveState::NotRequested, Duration::ZERO, true)
            .unwrap();
        let accepted = doc.drain_pending_accept(Duration::ZERO).unwrap();

        assert_eq!(text(&doc), "x".repeat(1000) + " bar");
        assert_eq!(
            doc.selections.selections,
            [Selection::caret(1000), Selection::caret(1004)]
        );
        assert!(doc.snippet.is_none());
        assert_eq!(doc.completion.accept_logs, 1);
        assert_eq!(accepted.warnings, [Warning::SkippedCaret]);
    }
    #[test]
    fn a_snippet_with_merged_first_stop_selections_places_the_final_caret() {
        use super::super::completion::ResolveState;

        let mut doc = document("fo");
        let item = accept_item(&mut doc, "$1$1x$0", true);
        doc.hold_pending_accept(item, ResolveState::NotRequested, Duration::ZERO, true)
            .unwrap();
        doc.drain_pending_accept(Duration::ZERO).unwrap();

        assert_eq!(text(&doc), "x");
        assert_eq!(doc.selections, SelectionSet::caret(1));
        assert!(doc.snippet.is_none());
    }

    #[test]
    fn a_refused_snippet_places_one_caret_per_participating_insertion() {
        for (snippet, primary, secondary) in
            [("g(${1:x}$0, $1$0)", 11, 3), ("g(${1:x}, $1)", 15, 7)]
        {
            let mut doc = document("fo fo bar");
            doc.selections = SelectionSet {
                selections: vec![
                    Selection::caret(5),
                    Selection::caret(2),
                    Selection { anchor: 9, head: 6 },
                ],
            };
            let item = accept_item(&mut doc, snippet, true);
            let plan = accept(&mut doc, &item, None);
            assert_eq!(text(&doc), "g(x, x) g(x, x) bar");
            assert_eq!(
                doc.selections.selections,
                [
                    Selection::caret(primary),
                    Selection::caret(secondary),
                    Selection {
                        anchor: 19,
                        head: 16,
                    },
                ],
                "{snippet}"
            );
            assert!(plan.stops.is_none());
            assert_eq!(plan.warnings, [Warning::SkippedCaret]);
        }
    }
    #[test]
    fn the_primary_stays_index_zero() {
        let mut doc = document("fo fo");
        doc.selections = SelectionSet {
            selections: vec![Selection::caret(5), Selection::caret(2)],
        };
        let item = accept_item(&mut doc, "format", false);
        accept(&mut doc, &item, None);
        assert_eq!(
            doc.selections
                .selections
                .iter()
                .map(|s| s.head)
                .collect::<Vec<_>>(),
            [13, 6]
        );
    }
    #[test]
    fn emoji_and_nfd_edges_are_never_split() {
        let mut doc = document("😀");
        let mut item = accept_item(&mut doc, "X", false);
        item.ranges.main = MainEdit::Range(1..4);
        accept(&mut doc, &item, None);
        assert_eq!(text(&doc), "😀X");
        let mut doc = document("e\u{302}");
        let mut item = accept_item(&mut doc, "X", false);
        item.ranges.main = MainEdit::Range(1..3);
        accept(&mut doc, &item, None);
        assert_eq!(text(&doc), "X");
        let mut doc = document("ab e\u{302}");
        doc.selections = SelectionSet {
            selections: vec![Selection::caret(2), Selection::caret(6)],
        };
        let item = accept_item(&mut doc, "X", false);
        accept(&mut doc, &item, None);
        assert_eq!(text(&doc), "X e\u{302}");
    }
    #[test]
    fn a_thousand_carets_with_a_repeated_stop_insert_text_and_start_no_session() {
        let mut doc = document(&"a ".repeat(1000));
        doc.selections = SelectionSet {
            selections: (0..1000)
                .map(|index| Selection::caret(index * 2 + 1))
                .collect(),
        };
        let item = accept_item(&mut doc, "${1:x}-$1", true);
        let plan = accept(&mut doc, &item, None);
        assert_eq!(text(&doc), "x-x ".repeat(1000));
        assert!(plan.stops.is_none());
        assert_eq!(doc.selections.selections.len(), 1000);
        assert_eq!(plan.warnings, vec![Warning::MirrorLimit]);
        assert_eq!(doc.selections.selections[0], Selection::caret(3));
    }
    #[test]
    fn pair_positions_are_reported_only_for_empty_selections_before_a_closer() {
        for (snippet, expected) in [("f($0)", vec![2]), ("f(${1:x})$0", vec![])] {
            let mut doc = document("fo");
            let item = accept_item(&mut doc, snippet, true);
            let disabled = plan(&doc, &item, None, false).unwrap();
            assert!(disabled.pair_positions.is_empty());
            let plan = accept(&mut doc, &item, None);
            assert_eq!(plan.pair_positions, expected);
        }
    }
}
