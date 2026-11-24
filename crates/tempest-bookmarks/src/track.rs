use crate::AnchorState;
use tempest_text::AppliedEdit;

pub(crate) fn apply(line: &mut usize, state: &mut AnchorState, edit: &AppliedEdit) {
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
        *line = new_end;
    }
}
