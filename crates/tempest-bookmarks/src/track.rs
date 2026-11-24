use crate::{AnchorState, anchor::Context};
use tempest_text::AppliedEdit;

pub(crate) fn apply(
    line: &mut usize,
    state: &mut AnchorState,
    end_column: Option<usize>,
    context: Context,
    edit: &AppliedEdit,
) {
    let start = edit.start_position;
    let old_end = edit.old_end_position.row;
    let new_end = edit.new_end_position.row;

    // The order matters when a multi-line edit also removes the entire row.
    if *line < start.row {
        return;
    }
    if *line > old_end {
        *line = (*line - old_end) + new_end;
    } else if *line < old_end && (start.row < *line || start.column == 0) {
        *line = start.row;
        *state = AnchorState::Approximate;
    } else if start.row == *line && *line == old_end {
        if edit.deleted_text.is_empty() && start.column == 0 && edit.inserted_text.ends_with('\n') {
            *line = new_end;
        }
    } else if start.row < *line && *line == old_end {
        let end = edit.old_end_position.column;
        let removed_line = end > 0
            && end_column.map_or_else(
                || {
                    edit.deleted_text
                        .rsplit_once('\n')
                        .is_some_and(|(_, tail)| context.matches_line(tail))
                },
                |column| end >= column,
            );
        if removed_line {
            *line = start.row;
            *state = AnchorState::Approximate;
        } else {
            *line = new_end;
        }
    }
}

pub(crate) fn update_end_columns(columns: &mut Vec<usize>, edit: &AppliedEdit) -> Option<usize> {
    let start = edit.start_position;
    let old_end = edit.old_end_position;
    let old_rows = columns.get(start.row..=old_end.row)?;
    let end_column = *old_rows.last()?;
    let suffix = end_column.checked_sub(old_end.column)?;
    if start.column > old_rows[0] {
        return None;
    }

    let mut replacement: Vec<_> = edit.inserted_text.split('\n').map(str::len).collect();
    replacement[0] += start.column;
    *replacement
        .last_mut()
        .expect("split yields at least one row") += suffix;
    columns.splice(start.row..=old_end.row, replacement);
    Some(end_column)
}
