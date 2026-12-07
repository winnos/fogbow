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
    Debugger,
    Todo,
    CodeVision,
    Scopes,
    Frameworks,
    FileWatchers,
    Python,
    Rust,
    Agents,
}

#[derive(Clone, Copy)]
pub(crate) enum Group {
    Editor,
    Languages,
    VersionControl,
    Completion,
    Debugger,
    Todo,
    CodeVision,
    Scopes,
    Frameworks,
    Tools,
}

pub struct Sizing {
    pub min_width: f32,
    pub max_width: f32,
    pub width_ratio: f32,
    pub min_height: f32,
    pub max_height: f32,
    pub height_ratio: f32,
}

pub fn size(viewport: (f32, f32), sizing: Sizing, margin: f32) -> (f32, f32) {
    let axis = |extent: f32, ratio: f32, min, max| {
        (extent * ratio)
            .clamp(min, max)
            .min((extent - 2. * margin).max(0.))
    };
    (
        axis(
            viewport.0,
            sizing.width_ratio,
            sizing.min_width,
            sizing.max_width,
        ),
        axis(
            viewport.1,
            sizing.height_ratio,
            sizing.min_height,
            sizing.max_height,
        ),
    )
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
    debugger_expanded: bool,
    pub(crate) inline_values_error: Option<String>,
    todo_expanded: bool,
    pub(crate) todo_input: LineInput,
    pub(crate) todo_scroll: Cell<f32>,
    pub(crate) todo_error: Option<String>,
    code_vision_expanded: bool,
    pub(crate) code_vision_error: Option<String>,
    frameworks_expanded: bool,
    tools_expanded: bool,
    pub(crate) watchers: Option<super::settings_watchers::WatcherSettings>,
    pub(crate) scopes: Option<super::scopes::ScopeSettings>,
    pub(crate) alias_manual: bool,
    pub(crate) alias_path: LineInput,
    pub(crate) alias_status: Option<String>,
    pub(crate) alias_error: Option<String>,
    pub(crate) alias_scroll: Cell<f32>,
    pub(crate) conda_path: LineInput,
    pub(crate) conda_scroll: Cell<f32>,
    pub(crate) conda_error: Option<String>,
    pub(crate) rust: Option<super::rust_settings::Draft>,
    pub(crate) agents: Option<super::agent_chat::settings::Draft>,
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
            debugger_expanded: true,
            inline_values_error: None,
            todo_expanded: true,
            todo_input: LineInput::default(),
            todo_scroll: Cell::default(),
            todo_error: None,
            code_vision_expanded: true,
            code_vision_error: None,
            frameworks_expanded: true,
            tools_expanded: true,
            watchers: None,
            scopes: None,
            alias_manual: false,
            alias_path: LineInput::default(),
            alias_status: None,
            alias_error: None,
            alias_scroll: Cell::default(),
            conda_path: LineInput::default(),
            conda_scroll: Cell::default(),
            conda_error: None,
            rust: None,
            agents: None,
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
            Group::Debugger => self.debugger_expanded,
            Group::Todo => self.todo_expanded,
            Group::CodeVision => self.code_vision_expanded,
            Group::Scopes => true,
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
            Group::Debugger => &mut self.debugger_expanded,
            Group::Todo => &mut self.todo_expanded,
            Group::CodeVision => &mut self.code_vision_expanded,
            Group::Scopes => return,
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
    fn dialog_scales_between_the_token_limits_and_fits_the_viewport() {
        for (viewport, expected) in [
            ((1440., 872.), (1036.8, 680.16)),
            ((1000., 600.), (720., 480.)),
            ((640., 400.), (608., 368.)),
            ((1920., 1080.), (1080., 780.)),
            ((20., 20.), (0., 0.)),
        ] {
            let sizing = Sizing {
                min_width: 720.,
                max_width: 1080.,
                width_ratio: 0.72,
                min_height: 480.,
                max_height: 780.,
                height_ratio: 0.78,
            };
            let (width, height) = size(viewport, sizing, 16.);
            assert!((width - expected.0).abs() < 0.001, "{viewport:?}: {width}");
            assert!(
                (height - expected.1).abs() < 0.001,
                "{viewport:?}: {height}"
            );
        }
    }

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
