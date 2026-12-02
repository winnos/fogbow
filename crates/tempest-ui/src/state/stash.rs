//! Stash form and selection state, independent of the workbench.

use tempest_git::{ChangedFile, Stash, StashSaveOptions};

use super::line_input::LineInput;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FormFocus {
    #[default]
    Message,
    KeepIndex,
    IncludeUntracked,
    Create,
    Cancel,
}

#[derive(Debug, PartialEq, Eq)]
pub enum FormEffect {
    Submit,
    Close,
}

#[derive(Default)]
pub struct StashForm {
    pub message: LineInput,
    pub keep_index: bool,
    pub include_untracked: bool,
    pub focus: FormFocus,
}

impl StashForm {
    pub fn key(&mut self, key: &str, composing: bool) -> Option<FormEffect> {
        use FormFocus::*;
        if composing {
            return None;
        }
        match (key, self.focus) {
            ("escape", _) | ("enter" | "space", Cancel) => Some(FormEffect::Close),
            ("enter", _) | ("space", Create) => Some(FormEffect::Submit),
            ("space", KeepIndex) => {
                self.keep_index = !self.keep_index;
                None
            }
            ("space", IncludeUntracked) => {
                self.include_untracked = !self.include_untracked;
                None
            }
            _ => None,
        }
    }

    pub fn tab(&mut self, reverse: bool) {
        use FormFocus::*;
        self.focus = match (self.focus, reverse) {
            (Message, false) | (IncludeUntracked, true) => KeepIndex,
            (KeepIndex, false) | (Create, true) => IncludeUntracked,
            (IncludeUntracked, false) | (Cancel, true) => Create,
            (Create, false) | (Message, true) => Cancel,
            (Cancel, false) | (KeepIndex, true) => Message,
        };
    }

    pub fn options(&self) -> StashSaveOptions {
        StashSaveOptions {
            keep_index: self.keep_index,
            include_untracked: self.include_untracked,
        }
    }
}

#[derive(Default)]
pub struct StashList {
    pub rows: Vec<Stash>,
    pub selected: Option<usize>,
    pub changes: Option<(String, Result<Vec<ChangedFile>, String>)>,
}

impl StashList {
    pub fn selected(&self) -> Option<&Stash> {
        self.rows.get(self.selected?)
    }

    pub fn adopt(&mut self, rows: Vec<Stash>) {
        self.selected = match self.selected() {
            Some(entry) => rows.iter().position(|row| row.oid == entry.oid),
            None if self.rows.is_empty() && !rows.is_empty() => Some(0),
            None => None,
        };
        self.rows = rows;
        if self.changes.as_ref().map(|(oid, _)| oid) != self.selected().map(|row| &row.oid) {
            self.changes = None;
        }
    }

    pub fn row_label(stash: &Stash) -> String {
        let mut label = format!("stash@{{{}}}  {}", stash.index, stash.message);
        if let Some(branch) = &stash.branch {
            label.push_str("  ");
            label.push_str(branch);
        }
        label
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn enter_submits_only_when_nothing_is_composing() {
        let mut form = StashForm::default();
        assert_eq!(form.key("enter", true), None);
        assert_eq!(form.key("enter", false), Some(FormEffect::Submit));
    }

    #[test]
    fn tab_moves_focus_through_the_field_checkboxes_and_buttons() {
        use FormFocus::*;
        let mut form = StashForm::default();
        for focus in [KeepIndex, IncludeUntracked, Create, Cancel, Message] {
            form.tab(false);
            assert_eq!(form.focus, focus);
        }
        for focus in [Cancel, Create, IncludeUntracked, KeepIndex, Message] {
            form.tab(true);
            assert_eq!(form.focus, focus);
        }
    }

    #[test]
    fn space_toggles_the_focused_checkbox() {
        let mut form = StashForm::default();
        form.tab(false);
        assert_eq!(form.key("space", false), None);
        assert!(form.keep_index);
        assert!(!form.include_untracked);
        form.tab(false);
        assert_eq!(form.key("space", false), None);
        assert!(form.include_untracked);
        form.tab(true);
        form.key("space", false);
        assert!(!form.keep_index);
    }

    #[test]
    fn options_reflect_both_checkboxes() {
        let form = StashForm {
            include_untracked: true,
            keep_index: true,
            ..Default::default()
        };
        assert_eq!(
            form.options(),
            StashSaveOptions {
                include_untracked: true,
                keep_index: true,
            }
        );
    }

    pub(crate) fn entry(index: usize, oid: &str) -> Stash {
        Stash {
            index,
            oid: oid.into(),
            message: format!("Work {index}"),
            branch: Some("main".into()),
            time: 0,
            base: String::new(),
            has_untracked: false,
        }
    }

    #[test]
    fn the_list_keeps_its_selection_by_commit_id_across_reloads() {
        let mut list = StashList::default();
        list.adopt(vec![entry(0, "newest"), entry(1, "older")]);
        list.selected = Some(1);
        list.adopt(vec![entry(0, "older")]);
        assert_eq!(list.selected().unwrap().oid, "older");
        list.adopt(vec![entry(0, "different")]);
        assert!(list.selected().is_none());
        list.adopt(vec![entry(0, "different")]);
        assert!(list.selected().is_none());
    }
}
