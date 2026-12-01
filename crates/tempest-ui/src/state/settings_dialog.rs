use super::focus::FocusRegion;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    TypeScriptServer,
    CodeStyle,
}

pub struct SettingsDialog {
    pub page: Page,
    pub(crate) previous_focus: FocusRegion,
    editor_expanded: bool,
    languages_expanded: bool,
}

impl SettingsDialog {
    pub(crate) fn open(page: Page, previous_focus: FocusRegion) -> Self {
        Self {
            page,
            previous_focus,
            editor_expanded: true,
            languages_expanded: true,
        }
    }

    pub(crate) fn group_expanded(&self, page: Page) -> bool {
        match page {
            Page::CodeStyle => self.editor_expanded,
            Page::TypeScriptServer => self.languages_expanded,
        }
    }

    pub(crate) fn toggle_group(&mut self, page: Page) {
        let expanded = match page {
            Page::CodeStyle => &mut self.editor_expanded,
            Page::TypeScriptServer => &mut self.languages_expanded,
        };
        *expanded = !*expanded;
    }
}
