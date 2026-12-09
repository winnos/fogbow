//! Fixed action metadata and pure availability rules. The owner of a behavior
//! supplies its handler; metadata alone never makes an action live.
mod table;
pub(crate) use table::action_table;

pub const CTRL: u8 = 1;
pub const ALT: u8 = 2;
pub const SHIFT: u8 = 4;
pub const CMD: u8 = 8;
pub const FN: u8 = 16;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Shortcut<Key = String> {
    pub key: Key,
    pub modifiers: u8,
}

impl<Key: AsRef<str>> Shortcut<Key> {
    pub fn text(&self) -> String {
        let mut text = String::new();
        for (flag, glyph) in [
            (CTRL, "⌃"),
            (ALT, "⌥"),
            (SHIFT, "⇧"),
            (CMD, "⌘"),
            (FN, "fn"),
        ] {
            if self.modifiers & flag != 0 {
                text.push_str(glyph);
            }
        }
        text.push_str(&match self.key.as_ref() {
            "tab" => "⇥".into(),
            "left" => "←".into(),
            "right" => "→".into(),
            "up" => "↑".into(),
            "down" => "↓".into(),
            "enter" => "⏎".into(),
            "backspace" => "⌫".into(),
            "delete" => "⌦".into(),
            "escape" => "⎋".into(),
            "space" => "Space".into(),
            "home" => "↖".into(),
            "end" => "↘".into(),
            "shift" => "⇧".into(),
            "control" => "⌃".into(),
            "alt" => "⌥".into(),
            "platform" => "⌘".into(),
            "function" => "fn".into(),
            key => key.to_uppercase(),
        });
        text
    }

    pub fn keystroke(&self) -> String {
        let mut text = String::new();
        for (flag, name) in [
            (CTRL, "ctrl-"),
            (ALT, "alt-"),
            (SHIFT, "shift-"),
            (CMD, "cmd-"),
            (FN, "fn-"),
        ] {
            if self.modifiers & flag != 0 {
                text.push_str(name);
            }
        }
        text.push_str(self.key.as_ref());
        text
    }
}

const fn key(key: &'static str, modifiers: u8) -> Option<Shortcut<&'static str>> {
    Some(Shortcut { key, modifiers })
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ActionContext {
    pub editor_focused: bool,
    pub has_comment_token: bool,
    pub composing: bool,
    pub selection_count: usize,
    pub dialog_open: bool,
    pub popup_open: bool,
    pub tab_switcher_open: bool,
    pub has_active_tab: bool,
    pub read_only: bool,
    pub large_file: bool,
    pub has_selection: bool,
    pub document_writable: bool,
    pub document_has_selection: bool,
    pub find_open: bool,
    pub replace_open: bool,
    pub find_scoped: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    pub can_go_back: bool,
    pub can_go_to_edit: bool,
    pub can_go_forward: bool,
    pub server_ready: bool,
    pub server_connected: bool,
    pub can_hover: bool,
    pub can_signature: bool,
    pub can_complete: bool,
    pub json_schema: bool,
    pub can_type_definition: bool,
    pub can_implementation: bool,
    pub can_document_symbols: bool,
    pub can_workspace_symbols: bool,
    pub has_problems: bool,
    pub server_restartable: bool,
    pub typescript_serves_active_document: bool,
    pub dirty_count: usize,
    pub tab_count: usize,
    pub project_visible: bool,
    pub can_reveal: bool,
    pub dock_visible: bool,
    pub dock_focused: bool,
    pub terminal_focused: bool,
    pub terminal_has_selection: bool,
    pub run_can_stop: bool,
    pub run_can_rerun: bool,
    pub run_dialog_text: bool,
    pub can_run_selected: bool,
    pub temporary_selected: bool,
    pub run_has_url: bool,
    pub git_repo: bool,
    pub git_change_at_caret: bool,
    pub git_file: bool,
    pub git_view: bool,
    pub git_conflicts: bool,
    pub git_merge_view: bool,
    pub git_merge_chunk: bool,
    pub git_merge_whole_file: bool,
    pub git_busy: bool,
    pub clone_dialog_text: bool,
    pub commit_focus: bool,
    pub has_project: bool,
    pub find_sessions: bool,
    pub find_results_focus: bool,
    pub find_replace_ready: bool,
    pub find_replace_selected: bool,
    pub can_references: bool,
    pub server_starting: bool,
    pub multiple_find_tabs: bool,
    pub can_toggle_breakpoint: bool,
    pub breakpoint_at_caret: bool,
    pub can_debug_selected: bool,
    pub debug_live: bool,
    pub debug_stopped: bool,
    pub debug_running: bool,
    pub can_quick_evaluate: bool,
    pub can_run_tests_in_file: bool,
    pub tests_can_rerun: bool,
    pub tests_have_failures: bool,
    pub can_go_to_test_or_subject: bool,
    pub bottom_dock_visible: bool,
    pub side_dock_focused: bool,
    pub bottom_dock_focused: bool,
    pub can_toggle_tool_windows: bool,
    pub can_jump_to_tool_window: bool,
    pub can_close_project: bool,
    pub workspace_can_undo: bool,
    pub workspace_can_redo: bool,
    pub refactor_preview_open: bool,
    pub can_code_action: bool,
    pub can_rename_symbol: bool,
    pub symbol_rename_active: bool,
    pub rename_dialog_text: bool,
    pub refactor_families: Option<u16>,
    pub tree_item_selected: bool,
    pub move_dialog_text: bool,
    pub problems_window_focused: bool,
    pub eslint_active: bool,
    pub can_reformat: bool,
    pub save_actions_running: bool,
    pub debug_attached: bool,
    pub can_call_hierarchy: bool,
    pub editor_group_count: usize,
    pub can_split: bool,
    pub editor_group_tab_count: Option<usize>,
    pub can_soft_wrap: bool,
    pub history_target: bool,
    pub history_revision: bool,
    pub history_list_focused: bool,
    pub history_selection: bool,
    pub history_ready: bool,
    pub history_view: bool,
    pub run_file: bool,
    pub run_file_available: bool,
    pub compile_typescript: bool,
    pub install_available: bool,
    pub install_notice: bool,
    pub text_field_target: bool,
    pub editor_region: bool,
    pub highlight_covered: bool,
    pub project_errors_available: bool,
    pub highlighting_status_hidden: bool,
    pub server_out_of_memory: bool,

    pub git_history_target: bool,
    pub git_history_selection: bool,
    pub stash_dialog_text: bool,

    pub script_document: bool,
    pub web_language_document: bool,
    pub web_servers_restartable: bool,
    pub local_definition: bool,
    pub can_web_complete: bool,
    pub can_web_hover: bool,
    pub stylelint_active: bool,
    pub emmet_document: bool,
    pub run_can_debug_url: bool,
    pub tests_can_rerun_with_coverage: bool,
    pub bookmark_target: bool,
    pub bookmarks_available: bool,
    pub bookmark_file_target: bool,
    pub file_watchers_status: bool,
    pub npm_manifest: bool,
    pub can_check_dependency_vulnerabilities: bool,
    pub ruff_intention: bool,
    pub rust_analyzer_install_available: bool,
    pub web_action_document: bool,
    pub can_run_all_cargo_tests: bool,
    pub rust_lsp_can_start: bool,
    pub agent_install_available: bool,
    pub agent_chat_available: bool,
}

fn ask_agent_about_selection(c: &ActionContext) -> bool {
    c.agent_chat_available && c.document_has_selection
}

fn python_interpreter_menu(c: &ActionContext) -> bool {
    c.has_project && !c.dialog_open && !c.popup_open
}

pub type EnabledRule = fn(&ActionContext) -> bool;

#[derive(Debug)]
pub struct ActionSpec {
    pub id: ActionId,
    pub identifier: &'static str,
    pub title: &'static str,
    /// Short labels mandated by nested/context menus, still from this table.
    pub context_title: Option<&'static str>,
    pub shortcut: Option<Shortcut<&'static str>>,
    pub milestone: u8,
    pub palette_listable: bool,
    pub enabled_rule: Option<EnabledRule>,
}

impl ActionSpec {
    pub fn is_built(&self) -> bool {
        self.enabled_rule.is_some()
    }

    pub fn enabled(&self, context: &ActionContext, handler_present: bool) -> bool {
        // Leave these chords to the handlers that check text composition first.
        if (context.symbol_rename_active || context.move_dialog_text)
            && matches!(
                self.id,
                ActionId::InsertNewline
                    | ActionId::Indent
                    | ActionId::Outdent
                    | ActionId::CollapseSelections
            )
        {
            return false;
        }
        let line_edit = matches!(
            self.id,
            ActionId::Undo
                | ActionId::Redo
                | ActionId::Cut
                | ActionId::Copy
                | ActionId::Paste
                | ActionId::PasteSimple
                | ActionId::SelectAll
        );
        (!context.dialog_open
            || (context.run_dialog_text
                || context.clone_dialog_text
                || context.rename_dialog_text
                || context.stash_dialog_text
                || context.move_dialog_text)
                && line_edit)
            && (!context.popup_open
                || matches!(self.id, ActionId::GoToFile | ActionId::CommandPalette)
                || (!context.tab_switcher_open && line_edit)
                || (context.tab_switcher_open
                    && matches!(
                        self.id,
                        ActionId::NextRecentTab | ActionId::PreviousRecentTab
                    )))
            && handler_present
            && (self.id != ActionId::RunTestsWithCoverage || context.tests_can_rerun_with_coverage)
            && (self.enabled_rule.is_some_and(|rule| rule(context))
                && !(self.id == ActionId::GoToDefinition && context.web_action_document)
                || self.id == ActionId::GoToDefinition && context.local_definition)
    }

    pub fn effective_tooltip_shortcut(&self, keymap: &super::keymap::Keymap) -> Option<String> {
        keymap
            .effective_shortcut(self.id)
            .map(|binding| format!("({})", binding.text()))
    }

    pub fn effective_tooltip_lines(&self, keymap: &super::keymap::Keymap) -> Vec<String> {
        let mut lines = self.tooltip_lines();
        lines[0] = match self.effective_tooltip_shortcut(keymap) {
            Some(shortcut) => format!("{} {}", self.title, shortcut),
            None => self.title.to_owned(),
        };
        lines
    }

    pub fn tooltip_shortcut(&self) -> Option<String> {
        self.shortcut
            .map(|shortcut| format!("({})", shortcut.text()))
    }

    pub fn tooltip_lines(&self) -> Vec<String> {
        let title = match self.tooltip_shortcut() {
            Some(shortcut) => format!("{} {}", self.title, shortcut),
            None => self.title.to_owned(),
        };
        let mut lines = vec![title];
        if !self.is_built() {
            lines.push(format!("Coming in milestone {}", self.milestone));
        }
        lines
    }
}

macro_rules! define_table {
    ($( $id:ident, $identifier:literal, $title:literal, $context_title:expr, $shortcut:expr, $milestone:literal, $rule:expr, $palette_listable:literal; )*) => {
        #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
        pub enum ActionId { $( $id, )* }
        pub static ACTIONS: &[ActionSpec] = &[$(ActionSpec {
            id: ActionId::$id, identifier: $identifier, title: $title, context_title: $context_title,
            shortcut: $shortcut, milestone: $milestone, enabled_rule: $rule,
            palette_listable: $palette_listable,
        },)*];
        impl ActionId {
            pub fn spec(self) -> &'static ActionSpec { &ACTIONS[self as usize] }
            pub fn from_identifier(identifier: &str) -> Option<Self> {
                match identifier { $($identifier => Some(Self::$id),)* _ => None }
            }
        }
    }
}
action_table!(define_table);

fn always(_: &ActionContext) -> bool {
    true
}

fn active(c: &ActionContext) -> bool {
    c.has_active_tab
}
fn find(c: &ActionContext) -> bool {
    active(c)
}
fn find_command(c: &ActionContext) -> bool {
    active(c) && c.find_open
}
fn find_scope(c: &ActionContext) -> bool {
    find_command(c) && (c.find_scoped || c.document_has_selection)
}
fn replace_command(c: &ActionContext) -> bool {
    c.find_open && c.replace_open && c.document_writable
}
fn writable(c: &ActionContext) -> bool {
    active(c) && !c.read_only
}
fn save(c: &ActionContext) -> bool {
    (writable(c) && c.document_writable) || c.git_merge_view
}
fn selected(c: &ActionContext) -> bool {
    active(c) && (c.has_selection || c.editor_focused)
}
fn cut(c: &ActionContext) -> bool {
    writable(c) && (c.has_selection || c.editor_focused)
}
fn undo(c: &ActionContext) -> bool {
    c.workspace_can_undo || (writable(c) || c.git_merge_view) && c.can_undo
}
fn redo(c: &ActionContext) -> bool {
    c.workspace_can_redo || (writable(c) || c.git_merge_view) && c.can_redo
}
fn back(c: &ActionContext) -> bool {
    c.can_go_back
}
fn forward(c: &ActionContext) -> bool {
    c.can_go_forward
}
fn definition(c: &ActionContext) -> bool {
    active(c) && c.server_ready && !c.large_file
}
fn type_definition(c: &ActionContext) -> bool {
    definition(c) && c.can_type_definition
}
fn structure(c: &ActionContext) -> bool {
    active(c) && c.server_ready && !c.large_file && c.can_document_symbols
}
fn workspace_symbols(c: &ActionContext) -> bool {
    c.server_connected && c.can_workspace_symbols
}
fn implementation(c: &ActionContext) -> bool {
    definition(c) && c.can_implementation
}
fn signature_command(c: &ActionContext) -> bool {
    caret_plain(c) && c.server_ready && c.can_signature && c.selection_count == 1
}
fn completion_command(c: &ActionContext) -> bool {
    caret_plain(c)
        && (c.json_schema
            || c.can_web_complete
            || (c.server_ready && c.can_complete)
            || (c.rust_lsp_can_start && !c.symbol_rename_active))
        && !c.read_only
        && !c.large_file
}
fn hover_command(c: &ActionContext) -> bool {
    caret_plain(c)
        && (c.json_schema
            || c.can_web_hover
            || (c.server_ready && c.can_hover)
            || c.rust_lsp_can_start)
        && c.selection_count == 1
        && !c.large_file
}
fn restart_server(c: &ActionContext) -> bool {
    c.server_restartable && c.typescript_serves_active_document
}
fn problems(c: &ActionContext) -> bool {
    active(c) && c.has_problems
}
fn dirty(c: &ActionContext) -> bool {
    c.dirty_count > 0
}
fn others(c: &ActionContext) -> bool {
    active(c) && c.editor_group_tab_count.unwrap_or(c.tab_count) > 1
}
fn tabs(c: &ActionContext) -> bool {
    c.tab_count > 0
}

#[cfg(test)]
mod tests;

fn caret_plain(c: &ActionContext) -> bool {
    caret_command(c) && !c.composing
}
fn caret_command(c: &ActionContext) -> bool {
    active(c) && c.editor_focused
}
fn text_plain(c: &ActionContext) -> bool {
    caret_plain(c) && !c.read_only
}
fn text_command(c: &ActionContext) -> bool {
    caret_command(c) && !c.read_only
}

fn multiple_carets(c: &ActionContext) -> bool {
    caret_command(c) && c.selection_count > 1
}

fn comment(c: &ActionContext) -> bool {
    text_command(c) && c.has_comment_token
}

fn last_edit(c: &ActionContext) -> bool {
    c.can_go_to_edit
}

fn reveal(c: &ActionContext) -> bool {
    c.can_reveal
}

fn dock_open(c: &ActionContext) -> bool {
    c.dock_visible
}

fn terminal(c: &ActionContext) -> bool {
    c.terminal_focused
}

fn terminal_copy(c: &ActionContext) -> bool {
    terminal(c) && c.terminal_has_selection
}

fn dock_focus(c: &ActionContext) -> bool {
    c.dock_focused
}

fn run_stop(c: &ActionContext) -> bool {
    c.run_can_stop
}

fn run_rerun(c: &ActionContext) -> bool {
    c.run_can_rerun
}

fn run_selected(c: &ActionContext) -> bool {
    c.can_run_selected
}

fn temporary_selected(c: &ActionContext) -> bool {
    c.temporary_selected
}

fn run_url(c: &ActionContext) -> bool {
    c.run_has_url
}

fn git_change_at_caret(c: &ActionContext) -> bool {
    active(c) && c.git_repo && c.git_change_at_caret
}

fn git_file(c: &ActionContext) -> bool {
    active(c) && c.git_repo && c.git_file
}

fn git_view(c: &ActionContext) -> bool {
    active(c) && (c.git_view || c.git_merge_view)
}

fn git_diff_view(c: &ActionContext) -> bool {
    active(c) && c.git_view
}

fn git_conflicts(c: &ActionContext) -> bool {
    c.git_conflicts
}

fn git_merge_view(c: &ActionContext) -> bool {
    active(c) && c.git_merge_view && !(c.git_merge_whole_file && c.git_merge_chunk)
}

fn git_merge_chunk(c: &ActionContext) -> bool {
    active(c) && c.git_merge_chunk
}

fn git_merge_both(c: &ActionContext) -> bool {
    git_merge_chunk(c) && !c.git_merge_whole_file
}

fn git_repo(c: &ActionContext) -> bool {
    c.git_repo
}

fn git_idle(c: &ActionContext) -> bool {
    git_repo(c) && !c.git_busy
}

fn git_busy(c: &ActionContext) -> bool {
    git_repo(c) && c.git_busy
}

fn commit_focus(c: &ActionContext) -> bool {
    c.commit_focus
}

fn find_in_files(c: &ActionContext) -> bool {
    c.has_project
}

fn find_session(c: &ActionContext) -> bool {
    c.find_sessions
}

fn find_tab(c: &ActionContext) -> bool {
    find_session(c) || find_results(c)
}

fn find_results(c: &ActionContext) -> bool {
    c.find_results_focus
}

fn find_tabs(c: &ActionContext) -> bool {
    c.find_results_focus && c.multiple_find_tabs
}

fn replace_in_files_apply(c: &ActionContext) -> bool {
    c.find_replace_ready
}

fn replace_in_files_selected(c: &ActionContext) -> bool {
    c.find_replace_selected
}

fn find_usages(c: &ActionContext) -> bool {
    (definition(c) && c.can_references) || (active(c) && c.rust_lsp_can_start)
}

fn show_usages(c: &ActionContext) -> bool {
    caret_command(c)
        && !c.large_file
        && !c.web_action_document
        && (c.server_ready && c.can_references || c.server_starting)
}

fn breakpoint_toggle(c: &ActionContext) -> bool {
    c.can_toggle_breakpoint && !c.dock_focused
}

fn breakpoint_enabled(c: &ActionContext) -> bool {
    breakpoint_toggle(c) && c.breakpoint_at_caret
}

fn debug_selected(c: &ActionContext) -> bool {
    c.can_debug_selected
}

fn debug_live(c: &ActionContext) -> bool {
    c.debug_live
}

fn debug_stopped(c: &ActionContext) -> bool {
    c.debug_stopped
}

fn debug_running(c: &ActionContext) -> bool {
    c.debug_running
}

fn quick_evaluate(c: &ActionContext) -> bool {
    c.can_quick_evaluate
}

fn tests_in_file(c: &ActionContext) -> bool {
    c.can_run_tests_in_file
}

fn tests_rerun(c: &ActionContext) -> bool {
    c.tests_can_rerun
}

fn tests_rerun_failed(c: &ActionContext) -> bool {
    c.tests_can_rerun && c.tests_have_failures
}

fn test_or_subject(c: &ActionContext) -> bool {
    c.can_go_to_test_or_subject
}

fn bottom_dock_open(c: &ActionContext) -> bool {
    c.bottom_dock_visible
}

fn side_dock_focused(c: &ActionContext) -> bool {
    c.side_dock_focused
}

fn bottom_dock_focused(c: &ActionContext) -> bool {
    c.bottom_dock_focused
}

fn can_toggle_tool_windows(c: &ActionContext) -> bool {
    c.can_toggle_tool_windows
}

fn can_jump_to_tool_window(c: &ActionContext) -> bool {
    c.can_jump_to_tool_window
}

fn can_close_project(c: &ActionContext) -> bool {
    c.can_close_project
}

fn refactor_preview_open(c: &ActionContext) -> bool {
    c.refactor_preview_open
}

fn code_action(c: &ActionContext) -> bool {
    text_plain(c) && c.server_ready && c.can_code_action
}

fn rename_symbol(c: &ActionContext) -> bool {
    text_plain(c) && c.document_writable && (c.can_rename_symbol || c.rust_lsp_can_start)
}

fn refactor_this(c: &ActionContext) -> bool {
    code_action(c) && !c.symbol_rename_active
}

fn refactor_family(c: &ActionContext, family: super::refactor_menu::Family) -> bool {
    refactor_this(c)
        && c.refactor_families
            .is_none_or(|mask| mask & family.bit() != 0)
}

fn extract_variable(c: &ActionContext) -> bool {
    refactor_family(c, super::refactor_menu::Family::Variable)
}

fn extract_constant(c: &ActionContext) -> bool {
    refactor_family(c, super::refactor_menu::Family::Constant)
}

fn extract_function(c: &ActionContext) -> bool {
    refactor_family(c, super::refactor_menu::Family::Function)
}

fn extract_type_alias(c: &ActionContext) -> bool {
    refactor_family(c, super::refactor_menu::Family::TypeAlias)
}

fn extract_interface(c: &ActionContext) -> bool {
    refactor_family(c, super::refactor_menu::Family::Interface)
}

fn inline_symbol(c: &ActionContext) -> bool {
    refactor_family(c, super::refactor_menu::Family::Inline)
}

fn convert_export(c: &ActionContext) -> bool {
    refactor_family(c, super::refactor_menu::Family::Export)
}

fn convert_parameters(c: &ActionContext) -> bool {
    refactor_family(c, super::refactor_menu::Family::Destructure)
}

fn tree_item_selected(context: &ActionContext) -> bool {
    context.tree_item_selected
}

fn eslint_fix(c: &ActionContext) -> bool {
    text_command(c) && c.eslint_active
}

fn reformat(c: &ActionContext) -> bool {
    text_command(c) && c.can_reformat && !c.symbol_rename_active
}

fn optimize_imports(c: &ActionContext) -> bool {
    text_command(c) && c.server_ready && c.can_code_action && !c.web_action_document
}

fn save_actions_running(c: &ActionContext) -> bool {
    caret_plain(c) && c.save_actions_running
}

fn debug_attached(c: &ActionContext) -> bool {
    c.debug_live && c.debug_attached
}

fn call_hierarchy(c: &ActionContext) -> bool {
    c.can_call_hierarchy
}

fn type_info(c: &ActionContext) -> bool {
    caret_plain(c) && c.server_ready && c.can_hover && c.selection_count == 1 && !c.large_file
}

fn quick_definition(c: &ActionContext) -> bool {
    caret_plain(c)
}

fn can_split(c: &ActionContext) -> bool {
    c.can_split
}

fn multiple_groups(c: &ActionContext) -> bool {
    c.editor_group_count > 1 && !c.composing
}

fn can_split_move(c: &ActionContext) -> bool {
    can_split(c) && c.editor_group_tab_count.unwrap_or(c.tab_count) > 1
}

fn can_move_tab(c: &ActionContext) -> bool {
    multiple_groups(c) && can_split(c)
}

fn soft_wrap(c: &ActionContext) -> bool {
    active(c) && c.can_soft_wrap
}

fn history_target(c: &ActionContext) -> bool {
    c.history_target
}

fn history_revision(c: &ActionContext) -> bool {
    c.history_revision
}

fn history_selection(c: &ActionContext) -> bool {
    c.history_selection
}

fn history_ready(c: &ActionContext) -> bool {
    c.history_ready
}

fn can_open_recent_changes(c: &ActionContext) -> bool {
    c.history_ready && !c.popup_open && !c.dialog_open && !c.composing
}

fn history_view(c: &ActionContext) -> bool {
    c.history_view
}

fn run_file(c: &ActionContext) -> bool {
    c.run_file && c.run_file_available && !c.composing && !c.dialog_open && !c.popup_open
}

fn compile_typescript(context: &ActionContext) -> bool {
    context.compile_typescript
}

fn install_available(context: &ActionContext) -> bool {
    context.install_available
}

fn install_notice(context: &ActionContext) -> bool {
    context.install_notice
}

fn paste_simple(c: &ActionContext) -> bool {
    writable(c) && (c.editor_region || c.text_field_target)
}

fn paste_from_history(c: &ActionContext) -> bool {
    writable(c) && c.editor_region
}

fn move_symbol(c: &ActionContext) -> bool {
    refactor_family(c, super::refactor_menu::Family::Move)
}

fn power_save(c: &ActionContext) -> bool {
    c.has_project
}

fn highlight_level(c: &ActionContext) -> bool {
    active(c) && c.highlight_covered && !c.dialog_open
}

fn refresh_project_errors(c: &ActionContext) -> bool {
    c.has_project && c.project_errors_available
}

fn visible_highlighting_level(c: &ActionContext) -> bool {
    highlight_level(c) && !c.highlighting_status_hidden
}

fn server_out_of_memory(c: &ActionContext) -> bool {
    c.server_out_of_memory && c.server_restartable
}

fn git_history_target(c: &ActionContext) -> bool {
    c.git_repo && c.git_history_target
}

fn git_history_selection(c: &ActionContext) -> bool {
    c.git_repo && c.git_history_selection
}

fn surround_with(c: &ActionContext) -> bool {
    text_command(c) && c.script_document
}

fn generate(c: &ActionContext) -> bool {
    text_command(c) && c.editor_region && c.script_document
}

fn script_refactor(c: &ActionContext) -> bool {
    refactor_this(c) && c.script_document
}

fn safe_delete(c: &ActionContext) -> bool {
    (text_command(c) && c.script_document && !c.symbol_rename_active) || c.tree_item_selected
}

fn show_context_actions(c: &ActionContext) -> bool {
    if c.ruff_intention && text_plain(c) && c.document_writable {
        return true;
    }
    if c.npm_manifest && text_plain(c) && c.document_writable {
        return true;
    }
    code_action(c)
        || text_plain(c) && c.document_writable && (c.stylelint_active || c.rust_lsp_can_start)
}

fn stylelint_fix(c: &ActionContext) -> bool {
    text_command(c) && c.document_writable && c.stylelint_active
}

fn expand_emmet(c: &ActionContext) -> bool {
    text_plain(c) && c.document_writable && c.emmet_document
}

fn run_debug_url(c: &ActionContext) -> bool {
    run_url(c) && c.run_can_debug_url
}

fn bookmark_target(c: &ActionContext) -> bool {
    c.bookmark_target && c.editor_region && !c.dock_focused && !c.symbol_rename_active
}

fn bookmarks_available(c: &ActionContext) -> bool {
    c.bookmarks_available && !c.terminal_focused && !c.symbol_rename_active && !c.text_field_target
}

fn file_watchers_status(c: &ActionContext) -> bool {
    c.file_watchers_status && !c.dialog_open && !c.popup_open
}

fn check_dependency_vulnerabilities(c: &ActionContext) -> bool {
    c.can_check_dependency_vulnerabilities && !c.dialog_open
}
