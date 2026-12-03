//! Per-document inline hints and the byte windows they cover.
use super::color_swatches::Swatches;
use super::{folds::DisplayMap, lsp::InlayHint, settings::Settings};
use std::{
    ops::{Range, RangeInclusive},
    sync::Arc,
};
use tempest_lsp::inlay_hints::{Kind, Preferences};
use tempest_text::{AppliedEdit, AppliedTransaction, Buffer};
use unicode_segmentation::UnicodeSegmentation;

pub const LABEL_LIMIT: usize = 64;
pub const HINT_LIMIT: usize = 2_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bias {
    Before,
    After,
}

pub fn bias(kind: Kind) -> Bias {
    match kind {
        Kind::Parameter => Bias::After,
        Kind::Type | Kind::Other => Bias::Before,
    }
}

#[derive(Clone, Debug)]
pub struct Hint {
    pub byte: usize,
    pub label: Arc<str>,
    pub kind: Kind,
    pub bias: Bias,
    pub pad_left: bool,
    pub pad_right: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot(Arc<Vec<Hint>>, Swatches);

impl Snapshot {
    pub(crate) fn with_npm(self, npm: Snapshot) -> Self {
        if npm.0.is_empty() {
            return self;
        }
        if self.0.is_empty() {
            return Self(npm.0, self.1);
        }
        let mut hints = (*self.0).clone();
        hints.extend(npm.0.iter().cloned());
        hints.sort_by_key(|hint| hint.byte);
        Self(Arc::new(hints), self.1)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty() && self.1.is_empty()
    }

    pub(crate) fn with_swatches(mut self, swatches: &Swatches) -> Self {
        self.1 = swatches.clone();
        self
    }

    pub(crate) fn swatches(
        &self,
        bytes: RangeInclusive<usize>,
    ) -> &[tempest_syntax::color::Literal] {
        self.1.on_row(bytes)
    }

    pub fn on_row(&self, row_bytes: RangeInclusive<usize>) -> &[Hint] {
        let start = self
            .0
            .partition_point(|hint| hint.byte < *row_bytes.start());
        let len = self.0[start..].partition_point(|hint| hint.byte <= *row_bytes.end());
        &self.0[start..start + len]
    }

    pub fn shifted(&self, record: &AppliedTransaction) -> Snapshot {
        let swatches = self.1.shifted(record);
        if record
            .edits
            .first()
            .zip(self.0.last())
            .is_none_or(|(edit, last)| edit.old_range.start > last.byte)
        {
            return Snapshot(self.0.clone(), swatches);
        }
        let mut hints: Vec<_> = self
            .0
            .iter()
            .filter_map(|hint| {
                let mut byte = hint.byte;
                for edit in &record.edits {
                    if edit.old_range.start > byte {
                        break;
                    }
                    byte = shift_byte(byte, hint.bias, edit)?;
                }
                Some(Hint {
                    byte,
                    ..hint.clone()
                })
            })
            .collect();
        hints.sort_by_key(|hint| (hint.byte, hint.bias == Bias::Before));
        Snapshot(Arc::new(hints), swatches)
    }

    /// Paint over uncommitted marked text: hints inside the replaced range or at
    /// the composition point stay at its start, and later hints move with the text.
    pub fn composed(&self, record: &AppliedTransaction) -> Snapshot {
        let swatches = self.1.shifted(record);
        if self.0.is_empty() {
            return Snapshot(self.0.clone(), swatches);
        }
        let mut hints: Vec<_> = self
            .0
            .iter()
            .map(|hint| {
                let mut byte = hint.byte;
                for edit in &record.edits {
                    let old = &edit.old_range;
                    if old.start > byte {
                        break;
                    }
                    byte = if byte < old.end || byte == old.start {
                        edit.new_range.start
                    } else {
                        edit.new_range.end + (byte - old.end)
                    };
                }
                Hint {
                    byte,
                    ..hint.clone()
                }
            })
            .collect();
        hints.sort_by_key(|hint| (hint.byte, hint.bias == Bias::Before));
        Snapshot(Arc::new(hints), swatches)
    }
}

fn shift_byte(byte: usize, bias: Bias, edit: &AppliedEdit) -> Option<usize> {
    let old = &edit.old_range;
    if byte < old.start || (byte == old.start && (!old.is_empty() || bias == Bias::After)) {
        Some(byte)
    } else if byte >= old.end {
        Some(edit.new_range.end + (byte - old.end))
    } else {
        None
    }
}

#[derive(Default)]
pub struct Hints {
    snapshot: Snapshot,
    covered: Option<Range<usize>>,
}

impl Hints {
    pub fn snapshot(&self) -> Snapshot {
        self.snapshot.clone()
    }

    pub fn covered(&self) -> Option<Range<usize>> {
        self.covered.clone()
    }

    pub fn edited(&mut self, records: &[AppliedTransaction]) {
        let Some(covered) = &mut self.covered else {
            return;
        };
        for record in records {
            self.snapshot = self.snapshot.shifted(record);
            for edit in &record.edits {
                covered.start =
                    shift_byte(covered.start, Bias::After, edit).unwrap_or(edit.new_range.start);
                covered.end =
                    shift_byte(covered.end, Bias::Before, edit).unwrap_or(edit.new_range.end);
            }
        }
    }

    pub fn replace(&mut self, covered: Range<usize>, mut hints: Vec<InlayHint>) {
        hints.sort_by_key(|hint| (hint.byte, bias(hint.kind) == Bias::Before));
        self.covered = Some(covered);
        self.snapshot = Snapshot(
            Arc::new(
                hints
                    .into_iter()
                    .take(HINT_LIMIT)
                    .map(|hint| Hint {
                        byte: hint.byte,
                        label: truncate_label(hint.label),
                        kind: hint.kind,
                        bias: bias(hint.kind),
                        pad_left: hint.padding_left,
                        pad_right: hint.padding_right,
                    })
                    .collect(),
            ),
            Swatches::default(),
        );
    }

    /// Publish all runs of the latest answer as one snapshot, with visible rows
    /// taking priority over the margins when the answer exceeds the hint cap.
    /// Hints outside the requested window belong to another viewport and stay.
    pub fn replace_visible(
        &mut self,
        buffer: &Buffer,
        folds: &DisplayMap,
        visible: Range<usize>,
        covered: Range<usize>,
        mut hints: Vec<InlayHint>,
    ) {
        let to_end = covered.end == buffer.len_bytes();
        let inside = |byte: usize| {
            covered.start <= byte && (byte < covered.end || (to_end && byte == covered.end))
        };
        hints.retain(|hint| inside(hint.byte) && !folds.is_hidden(buffer.byte_to_line(hint.byte)));
        if hints.len() > HINT_LIMIT && !visible.is_empty() {
            hints.sort_by_cached_key(|hint| {
                let row = folds.to_display(buffer.byte_to_line(hint.byte));
                let distance = visible
                    .start
                    .saturating_sub(row)
                    .max(row.saturating_sub(visible.end - 1));
                (distance, hint.byte)
            });
            hints.truncate(HINT_LIMIT);
        }
        let previous = std::mem::take(&mut self.snapshot);
        let mut kept: Vec<_> = previous
            .0
            .iter()
            .filter(|hint| !inside(hint.byte))
            .cloned()
            .collect();
        let room = HINT_LIMIT.saturating_sub(hints.len());
        if kept.len() > room {
            kept.sort_by_key(|hint| {
                hint.byte
                    .abs_diff(covered.start)
                    .min(hint.byte.abs_diff(covered.end))
            });
            kept.truncate(room);
        }
        self.replace(covered.clone(), hints);
        if !kept.is_empty() {
            let mut merged = self.snapshot.0.to_vec();
            merged.extend(kept);
            merged.sort_by_key(|hint| (hint.byte, hint.bias == Bias::Before));
            self.snapshot = Snapshot(Arc::new(merged), Swatches::default());
        }
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Drop every stored hint of a kind that `after` turned off. Variable and
    /// return types share one kind, so turning off either drops both.
    pub fn remove_disabled(&mut self, before: &Preferences, after: &Preferences) {
        let off = |was: bool, now: bool| was && !now;
        let parameter = off(before.parameter_names, after.parameter_names);
        let types = off(before.variable_types, after.variable_types)
            || off(before.return_types, after.return_types);
        let other = off(before.enum_values, after.enum_values);
        let removed = |kind: Kind| match kind {
            Kind::Parameter => parameter,
            Kind::Type => types,
            Kind::Other => other,
        };
        if self.snapshot.0.iter().any(|hint| removed(hint.kind)) {
            let kept = self.snapshot.0.iter().filter(|hint| !removed(hint.kind));
            self.snapshot = Snapshot(Arc::new(kept.cloned().collect()), Swatches::default());
        }
    }
}

fn truncate_label(label: String) -> Arc<str> {
    let Some((limit, _)) = label.char_indices().nth(LABEL_LIMIT) else {
        return label.into();
    };
    let end = label
        .grapheme_indices(true)
        .map(|(start, grapheme)| start + grapheme.len())
        .take_while(|&end| end <= limit)
        .last()
        .unwrap_or(0);
    format!("{}…", &label[..end]).into()
}

/// Expand contiguous buffer rows by one viewport on either side.
pub fn request_window(buffer: &Buffer, rows: RangeInclusive<usize>) -> Range<usize> {
    let rows = *rows.start()..rows.end().saturating_add(1);
    let window = with_margin(rows, buffer.line_count());
    buffer.line_to_byte(window.start)..buffer.line_to_byte(window.end)
}

/// Expand in display rows, then convert the visible runs to separate LSP byte
/// ranges so folded bodies never become part of a request.
pub fn request_windows(
    buffer: &Buffer,
    folds: &DisplayMap,
    visible: Range<usize>,
) -> Vec<Range<usize>> {
    let window = with_margin(visible, folds.display_rows(buffer.line_count()));
    folds
        .runs(window)
        .map(|run| buffer.line_to_byte(run.start)..buffer.line_to_byte(run.end))
        .collect()
}

fn with_margin(rows: Range<usize>, count: usize) -> Range<usize> {
    let start = rows.start.min(count);
    let end = rows.end.clamp(start, count);
    let margin = end - start;
    start.saturating_sub(margin)..end.saturating_add(margin).min(count)
}

pub fn preferences(settings: &Settings, session_enabled: bool) -> Option<Preferences> {
    (settings.inlay_enabled && session_enabled).then_some(Preferences {
        parameter_names: settings.inlay_parameter_names,
        variable_types: settings.inlay_variable_types,
        return_types: settings.inlay_return_types,
        enum_values: settings.inlay_enum_values,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::folds::{Fold, Folds};
    use tempest_text::{Change, SelectionSet, Transaction};

    fn wire(byte: usize, kind: Kind) -> InlayHint {
        InlayHint {
            byte,
            label: "value".into(),
            kind,
            padding_left: true,
            padding_right: false,
        }
    }

    fn with_hints(covered: Range<usize>, entries: &[(usize, Kind)]) -> Hints {
        let mut hints = Hints::default();
        hints.replace(
            covered,
            entries
                .iter()
                .map(|&(byte, kind)| wire(byte, kind))
                .collect(),
        );
        hints
    }

    fn edit(
        buffer: &mut Buffer,
        selections: &mut SelectionSet,
        changes: Vec<Change>,
    ) -> AppliedTransaction {
        Transaction::new(changes, selections.clone(), SelectionSet::caret(0))
            .apply(buffer, selections)
            .unwrap()
    }

    fn anchors(hints: &Hints) -> Vec<usize> {
        hints
            .snapshot()
            .on_row(0..=usize::MAX)
            .iter()
            .map(|hint| hint.byte)
            .collect()
    }

    #[test]
    fn hints_are_kept_in_position_order() {
        let hints = with_hints(
            0..9,
            &[(7, Kind::Other), (1, Kind::Type), (4, Kind::Parameter)],
        );
        assert_eq!(anchors(&hints), [1, 4, 7]);
        let snapshot = hints.snapshot();
        let hint = &snapshot.on_row(1..=1)[0];
        assert!(hint.pad_left);
        assert!(!hint.pad_right);
    }

    #[test]
    fn a_row_includes_its_last_byte_and_excludes_the_next_row() {
        let hints = with_hints(
            0..9,
            &[
                (0, Kind::Type),
                (2, Kind::Type),
                (4, Kind::Type),
                (5, Kind::Type),
            ],
        );
        let snapshot = hints.snapshot();
        let row = snapshot.on_row(2..=4);
        assert_eq!(row.iter().map(|hint| hint.byte).collect::<Vec<_>>(), [2, 4]);
        assert!(snapshot.on_row(6..=8).is_empty());
    }

    #[test]
    fn an_insertion_before_an_anchor_shifts_it_and_the_covered_window() {
        let mut hints = with_hints(2..6, &[(3, Kind::Parameter)]);
        let mut buffer = Buffer::new("abcdef");
        let record = edit(
            &mut buffer,
            &mut SelectionSet::caret(0),
            vec![Change::new(1..1, "é")],
        );
        hints.edited(&[record]);
        assert_eq!(anchors(&hints), [5]);
        assert_eq!(hints.covered(), Some(4..8));
    }

    #[test]
    fn an_insertion_at_the_anchor_respects_the_bias() {
        let mut hints = with_hints(0..4, &[(2, Kind::Type), (2, Kind::Parameter)]);
        let mut buffer = Buffer::new("abcd");
        let record = edit(
            &mut buffer,
            &mut SelectionSet::caret(0),
            vec![Change::new(2..2, "xy")],
        );
        hints.edited(&[record]);
        let snapshot = hints.snapshot();
        assert_eq!(
            snapshot.on_row(2..=2).first().map(|hint| hint.kind),
            Some(Kind::Parameter)
        );
        assert_eq!(
            snapshot.on_row(4..=4).first().map(|hint| hint.kind),
            Some(Kind::Type)
        );
    }

    #[test]
    fn a_replacement_drops_only_the_anchors_strictly_inside_it() {
        let mut hints = with_hints(
            0..6,
            &[(1, Kind::Type), (2, Kind::Parameter), (4, Kind::Other)],
        );
        let mut buffer = Buffer::new("abcdef");
        let record = edit(
            &mut buffer,
            &mut SelectionSet::caret(0),
            vec![Change::new(1..4, "xy")],
        );
        hints.edited(&[record]);
        assert_eq!(anchors(&hints), [1, 3]);
    }

    #[test]
    fn a_deletion_covering_the_anchor_drops_the_hint() {
        let mut hints = with_hints(0..5, &[(2, Kind::Parameter)]);
        let mut buffer = Buffer::new("abcde");
        let record = edit(
            &mut buffer,
            &mut SelectionSet::caret(0),
            vec![Change::new(1..4, "")],
        );
        hints.edited(&[record]);
        assert!(hints.snapshot().is_empty());
        assert_eq!(hints.covered(), Some(0..2));
    }

    #[test]
    fn a_deletion_ending_at_the_anchor_keeps_the_hint() {
        let mut hints = with_hints(0..5, &[(3, Kind::Other)]);
        let mut buffer = Buffer::new("abcde");
        let record = edit(
            &mut buffer,
            &mut SelectionSet::caret(0),
            vec![Change::new(1..3, "")],
        );
        hints.edited(&[record]);
        assert_eq!(anchors(&hints), [1]);
    }

    #[test]
    fn an_undo_record_shifts_hints_back() {
        let mut hints = with_hints(0..5, &[(3, Kind::Type)]);
        let mut buffer = Buffer::new("abcde");
        let mut selections = SelectionSet::caret(0);
        let record = edit(
            &mut buffer,
            &mut selections,
            vec![Change::new(0..0, "x"), Change::new(2..3, "🌱")],
        );
        let undo = record.invert().apply(&mut buffer, &mut selections).unwrap();
        hints.edited(&[record]);
        assert_eq!(anchors(&hints), [7]);
        hints.edited(&[undo]);
        assert_eq!(anchors(&hints), [3]);
        assert_eq!(hints.covered(), Some(0..5));
    }

    #[test]
    fn a_shifted_snapshot_does_not_change_the_stored_anchors() {
        let hints = with_hints(0..4, &[(2, Kind::Type)]);
        let mut buffer = Buffer::new("abcd");
        let record = edit(
            &mut buffer,
            &mut SelectionSet::caret(0),
            vec![Change::new(2..2, "xy")],
        );
        assert_eq!(hints.snapshot().shifted(&record).on_row(4..=4).len(), 1);
        assert_eq!(anchors(&hints), [2]);
    }

    #[test]
    fn replace_keeps_only_the_latest_window() {
        let mut hints = with_hints(0..3, &[(1, Kind::Type)]);
        hints.replace(9..12, vec![wire(10, Kind::Other)]);
        assert_eq!(hints.covered(), Some(9..12));
        assert_eq!(anchors(&hints), [10]);
        hints.clear();
        assert_eq!(hints.covered(), None);
        assert!(hints.snapshot().is_empty());
    }

    #[test]
    fn a_viewport_reply_replaces_only_anchors_in_its_requested_rows() {
        let buffer = Buffer::new("one\ntwo\nthree");
        let mut hints = with_hints(
            0..buffer.len_bytes(),
            &[
                (1, Kind::Type),
                (5, Kind::Type),
                (8, Kind::Other),
                (13, Kind::Type),
            ],
        );
        hints.replace_visible(
            &buffer,
            &DisplayMap::default(),
            1..2,
            4..8,
            vec![wire(6, Kind::Type), wire(8, Kind::Parameter)],
        );
        assert_eq!(anchors(&hints), [1, 6, 8, 13]);
        assert_eq!(hints.snapshot().on_row(8..=8)[0].kind, Kind::Other);
    }

    #[test]
    fn a_window_adds_one_viewport_each_side_and_clamps_to_the_file() {
        let buffer = Buffer::new("0\n1\n2\n3\n4\n5\n6\n7\n8\n9");
        assert_eq!(request_window(&buffer, 4..=5), 4..16);
        assert_eq!(request_window(&buffer, 0..=1), 0..8);
        assert_eq!(request_window(&buffer, 8..=9), 12..buffer.len_bytes());
    }

    #[test]
    fn request_windows_skip_a_fold_of_three_thousand_lines() {
        let buffer = Buffer::new(&format!(
            "header\n{}visible\ntail",
            "hidden\n".repeat(3_000)
        ));
        let after_fold = buffer.line_to_byte(3_001);
        let mut folds = Folds::default();
        assert!(folds.insert(
            &buffer,
            Fold {
                start: "header".len(),
                end: after_fold - 1,
                closer: None
            }
        ));

        let windows = request_windows(&buffer, folds.map(), 1..2);
        assert_eq!(windows, [0..7, after_fold..buffer.len_bytes()]);

        let mut hints = Hints::default();
        let reply = (1..=3_001)
            .map(|row| wire(buffer.line_to_byte(row), Kind::Type))
            .collect();
        hints.replace_visible(&buffer, folds.map(), 1..2, 0..buffer.len_bytes(), reply);
        assert_eq!(anchors(&hints), [after_fold]);
    }

    #[test]
    fn labels_are_cut_on_a_grapheme_boundary() {
        let prefix = "a".repeat(LABEL_LIMIT - 1);
        let mut over = wire(0, Kind::Type);
        over.label = format!("{prefix}e\u{301}!");
        let mut at_limit = wire(1, Kind::Type);
        at_limit.label = "a".repeat(LABEL_LIMIT);
        let mut hints = Hints::default();
        hints.replace(0..2, vec![over, at_limit]);
        let snapshot = hints.snapshot();
        let row = snapshot.on_row(0..=1);
        assert_eq!(&*row[0].label, format!("{prefix}…"));
        assert_eq!(&*row[1].label, "a".repeat(LABEL_LIMIT));
    }

    #[test]
    fn the_hint_cap_returns_hints_in_position_order() {
        let mut hints = Hints::default();
        hints.replace(
            0..HINT_LIMIT + 2,
            (0..HINT_LIMIT + 2)
                .rev()
                .map(|byte| wire(byte, Kind::Type))
                .collect(),
        );
        assert!(anchors(&hints).into_iter().eq(0..HINT_LIMIT));
    }

    #[test]
    fn the_hint_cap_keeps_the_hints_closest_to_the_visible_rows() {
        let buffer = Buffer::new(&"x\n".repeat(HINT_LIMIT + 2));
        let visible_row = HINT_LIMIT;
        let mut hints = Hints::default();
        let reply = (0..HINT_LIMIT + 2)
            .map(|row| wire(buffer.line_to_byte(row), Kind::Type))
            .collect();
        hints.replace_visible(
            &buffer,
            &DisplayMap::default(),
            visible_row..visible_row + 1,
            0..buffer.len_bytes(),
            reply,
        );
        assert!(
            anchors(&hints)
                .into_iter()
                .eq((2..HINT_LIMIT + 2).map(|row| buffer.line_to_byte(row)))
        );
    }

    #[test]
    fn parameter_hints_have_after_bias_and_other_hints_have_before_bias() {
        assert_eq!(bias(Kind::Parameter), Bias::After);
        assert_eq!(bias(Kind::Type), Bias::Before);
        assert_eq!(bias(Kind::Other), Bias::Before);
    }

    #[test]
    fn the_four_kind_settings_map_to_their_preference_flags() {
        let defaults = Settings::default();
        assert_eq!(
            preferences(&defaults, true),
            Some(Preferences {
                parameter_names: true,
                variable_types: false,
                return_types: true,
                enum_values: true
            })
        );
        for [parameter_names, variable_types, return_types, enum_values] in [
            [true, false, false, false],
            [false, true, false, false],
            [false, false, true, false],
            [false, false, false, true],
        ] {
            let settings = Settings {
                inlay_parameter_names: parameter_names,
                inlay_variable_types: variable_types,
                inlay_return_types: return_types,
                inlay_enum_values: enum_values,
                ..defaults.clone()
            };
            assert_eq!(
                preferences(&settings, true),
                Some(Preferences {
                    parameter_names,
                    variable_types,
                    return_types,
                    enum_values
                })
            );
        }
    }

    #[test]
    fn the_master_setting_or_session_switch_disables_all_hints() {
        assert_eq!(preferences(&Settings::default(), false), None);
        let settings = Settings {
            inlay_enabled: false,
            ..Settings::default()
        };
        assert_eq!(preferences(&settings, true), None);
    }

    #[test]
    fn turning_a_kind_off_removes_only_its_hints_and_turning_one_on_removes_none() {
        let entries = [(1, Kind::Parameter), (2, Kind::Type), (3, Kind::Other)];
        let all = Preferences {
            parameter_names: true,
            variable_types: true,
            return_types: true,
            enum_values: true,
        };
        let cases: [(fn(&mut Preferences), Vec<usize>); 4] = [
            (|p| p.parameter_names = false, vec![2, 3]),
            (|p| p.variable_types = false, vec![1, 3]),
            (|p| p.return_types = false, vec![1, 3]),
            (|p| p.enum_values = false, vec![1, 2]),
        ];
        for (change, kept) in cases {
            let mut after = all.clone();
            change(&mut after);
            let mut hints = with_hints(0..10, &entries);
            hints.remove_disabled(&all, &after);
            assert_eq!(anchors(&hints), kept);
            assert_eq!(hints.covered(), Some(0..10));
            let mut hints = with_hints(0..10, &entries);
            hints.remove_disabled(&after, &all);
            assert_eq!(anchors(&hints), [1, 2, 3]);
        }
    }
}
