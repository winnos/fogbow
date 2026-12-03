use super::{focus::FocusRegion, line_input::LineInput};
use std::cell::Cell;
use tempest_text::{Buffer, SelectionSet};

const INVALID_MEMORY: &str = "Enter a whole number of megabytes";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    TypeScriptServer,
    CodeStyle,
    VersionControl,
    PostfixTemplates,
    WebLanguages,
    Frameworks,
    FileWatchers,
}

#[derive(Clone, Copy)]
pub(crate) enum Group {
    Editor,
    Languages,
    VersionControl,
    Completion,
    Frameworks,
    Tools,
}

pub struct SettingsDialog {
    pub page: Page,
    pub(crate) previous_focus: FocusRegion,
    editor_expanded: bool,
    languages_expanded: bool,
    pub(crate) memory: LineInput,
    pub(crate) auto: bool,
    pub(crate) error: Option<String>,
    pub(crate) memory_scroll: Cell<f32>,
    pub(crate) inline_author_error: Option<String>,
    version_control_expanded: bool,
    completion_expanded: bool,
    pub(crate) postfix_selected: usize,
    pub(crate) postfix_error: Option<String>,
    pub(crate) tailwind_error: Option<String>,
    frameworks_expanded: bool,
    tools_expanded: bool,
    pub(crate) watchers: Option<super::settings_watchers::WatcherSettings>,
    pub(crate) alias_manual: bool,
    pub(crate) alias_path: LineInput,
    pub(crate) alias_status: Option<String>,
    pub(crate) alias_error: Option<String>,
    pub(crate) alias_scroll: Cell<f32>,
}

impl SettingsDialog {
    pub(crate) fn open(page: Page, previous_focus: FocusRegion, setting_mb: u32) -> Self {
        let memory = if setting_mb == 0 {
            LineInput::default()
        } else {
            let text = setting_mb.to_string();
            LineInput {
                buffer: Buffer::new(&text),
                selections: SelectionSet::caret(text.len()),
                ..LineInput::default()
            }
        };
        Self {
            page,
            previous_focus,
            editor_expanded: true,
            languages_expanded: true,
            memory,
            auto: setting_mb == 0,
            error: None,
            memory_scroll: Cell::default(),
            inline_author_error: None,
            version_control_expanded: true,
            completion_expanded: true,
            postfix_selected: 0,
            postfix_error: None,
            tailwind_error: None,
            frameworks_expanded: true,
            tools_expanded: true,
            watchers: None,
            alias_manual: false,
            alias_path: LineInput::default(),
            alias_status: None,
            alias_error: None,
            alias_scroll: Cell::default(),
        }
    }

    pub(crate) fn set_automatic(&mut self, automatic: bool) {
        self.auto = automatic;
        if automatic {
            self.memory = LineInput::default();
            self.memory_scroll.set(0.0);
        }
        self.error = None;
    }

    pub(crate) fn parsed(&self) -> Result<u32, &'static str> {
        debug_assert!(self.memory.composition().is_none());
        if self.auto {
            return Ok(0);
        }
        let text = self.memory.buffer.serialize();
        if !text.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(INVALID_MEMORY);
        }
        text.parse::<u32>()
            .ok()
            .filter(|&mb| mb <= 65_536)
            .ok_or(INVALID_MEMORY)
    }

    pub(crate) fn group_expanded(&self, group: Group) -> bool {
        match group {
            Group::Editor => self.editor_expanded,
            Group::Languages => self.languages_expanded,
            Group::VersionControl => self.version_control_expanded,
            Group::Completion => self.completion_expanded,
            Group::Frameworks => self.frameworks_expanded,
            Group::Tools => self.tools_expanded,
        }
    }

    pub(crate) fn toggle_group(&mut self, group: Group) {
        let expanded = match group {
            Group::Editor => &mut self.editor_expanded,
            Group::Languages => &mut self.languages_expanded,
            Group::VersionControl => &mut self.version_control_expanded,
            Group::Completion => &mut self.completion_expanded,
            Group::Frameworks => &mut self.frameworks_expanded,
            Group::Tools => &mut self.tools_expanded,
        };
        *expanded = !*expanded;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_digits_up_to_the_range_parse() {
        let mut dialog = SettingsDialog::open(Page::TypeScriptServer, FocusRegion::Editor, 4096);
        for (text, value) in [("0", 0), ("1", 1), ("0001", 1), ("65536", 65536)] {
            dialog.memory.buffer = tempest_text::Buffer::new(text);
            assert_eq!(dialog.parsed(), Ok(value));
        }
        for text in [
            "",
            " 1",
            "1 ",
            "+1",
            "-1",
            "1.5",
            "tiếng",
            "３",
            "65537",
            "4294967296",
        ] {
            dialog.memory.buffer = tempest_text::Buffer::new(text);
            assert_eq!(
                dialog.parsed(),
                Err("Enter a whole number of megabytes"),
                "{text:?}"
            );
        }
        dialog.auto = true;
        assert_eq!(dialog.parsed(), Ok(0));
    }
}
