//! Find state and single-line text targets, independent of the rendering toolkit.
use super::{focus::FocusRegion, line_input::LineInput};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Field {
    #[default]
    Find,
    Replace,
}

#[derive(Default)]
pub struct FindBar {
    pub query: LineInput,
    pub replacement: LineInput,
    pub focused: Field,
}

pub fn line_action_context(context: &mut super::actions::ActionContext, input: Option<&LineInput>) {
    if let Some(input) = input {
        context.has_active_tab = true;
        context.read_only = false;
        context.has_selection = !input.visible_snapshot().1.selections[0].is_empty();
        context.can_undo = input.history.can_undo() || input.composition().is_some();
        context.can_redo = input.history.can_redo();
    }
}

pub fn line_target<'a>(
    picker: &'a Option<LineInput>,
    find: &'a Option<FindBar>,
    focus: FocusRegion,
) -> Option<&'a LineInput> {
    picker.as_ref().or_else(|| {
        let bar = find.as_ref().filter(|_| focus == FocusRegion::Find)?;
        Some(match bar.focused {
            Field::Find => &bar.query,
            Field::Replace => &bar.replacement,
        })
    })
}

pub fn line_target_mut<'a>(
    picker: &'a mut Option<LineInput>,
    find: &'a mut Option<FindBar>,
    focus: FocusRegion,
) -> Option<&'a mut LineInput> {
    picker.as_mut().or_else(|| {
        let bar = find.as_mut().filter(|_| focus == FocusRegion::Find)?;
        Some(match bar.focused {
            Field::Find => &mut bar.query,
            Field::Replace => &mut bar.replacement,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempest_text::{EditCommand, EditKind};

    fn insert(input: &mut LineInput, text: &str) {
        assert!(input.edit(
            EditCommand::Insert(text),
            EditKind::Isolated,
            std::time::Duration::ZERO
        ));
    }

    #[test]
    fn picker_input_wins_over_a_find_field() {
        let mut picker = Some(LineInput::default());
        let mut find = Some(FindBar::default());
        insert(
            line_target_mut(&mut picker, &mut find, FocusRegion::Find).unwrap(),
            "picker",
        );
        assert_eq!(
            line_target(&picker, &find, FocusRegion::Find)
                .unwrap()
                .text(),
            "picker"
        );
        assert_eq!(find.as_ref().unwrap().query.text(), "");
    }

    #[test]
    fn find_field_is_the_target_only_while_the_bar_owns_focus() {
        let mut picker = None;
        let mut find = Some(FindBar::default());
        for field in [Field::Find, Field::Replace] {
            find.as_mut().unwrap().focused = field;
            insert(
                line_target_mut(&mut picker, &mut find, FocusRegion::Find).unwrap(),
                "text",
            );
            assert_eq!(
                line_target(&picker, &find, FocusRegion::Find)
                    .unwrap()
                    .text(),
                "text"
            );
            for focus in [FocusRegion::Tree, FocusRegion::Query, FocusRegion::Editor] {
                assert!(line_target(&picker, &find, focus).is_none());
                assert!(line_target_mut(&mut picker, &mut find, focus).is_none());
            }
        }
        assert_eq!(find.as_ref().unwrap().query.text(), "text");
        assert_eq!(find.as_ref().unwrap().replacement.text(), "text");
    }

    #[test]
    fn closing_a_picker_keeps_the_find_fields_text() {
        let mut picker = Some(LineInput::default());
        let mut find = Some(FindBar::default());
        let bar = find.as_mut().unwrap();
        insert(&mut bar.query, "query");
        insert(&mut bar.replacement, "replacement");
        insert(
            line_target_mut(&mut picker, &mut find, FocusRegion::Find).unwrap(),
            "picker",
        );
        picker = None;
        assert!(line_target(&picker, &find, FocusRegion::Editor).is_none());
        assert_eq!(find.as_ref().unwrap().query.text(), "query");
        assert_eq!(find.as_ref().unwrap().replacement.text(), "replacement");
    }

    #[test]
    fn no_target_when_the_editor_owns_focus_with_the_bar_open() {
        let mut find = Some(FindBar::default());
        assert!(line_target(&None, &find, FocusRegion::Editor).is_none());
        assert!(line_target_mut(&mut None, &mut find, FocusRegion::Editor).is_none());
    }
}
