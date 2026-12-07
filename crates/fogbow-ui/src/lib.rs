pub mod actions;
pub mod anchored;
pub mod assets;
mod completion;
#[cfg(test)]
mod completion_tests;
pub mod foundation;
mod language;
mod snippet;
#[cfg(test)]
mod snippet_tests;
pub mod specimen;
pub mod state;
pub mod theme_adapter;

pub mod tooltip;

mod file_ops;
pub mod project_switch;
#[cfg(test)]
mod reveal_tests;
mod trash;
pub mod tree;
#[cfg(test)]
mod tree_refresh_tests;

pub mod measurement;

pub mod dialog;
mod tabs;

mod document_view;

mod menu;

mod toolbar;

mod editor;
mod fold;
#[cfg(test)]
mod fold_tests;

mod input;

mod diagnostics;
mod history;
mod hover;
#[cfg(test)]
mod hover_tests;
mod ime;
mod lsp;
mod navigation;
mod problems;
#[cfg(test)]
mod problems_tests;
mod signature;
#[cfg(test)]
mod signature_tests;
mod symbols;
#[cfg(test)]
mod symbols_tests;
mod syntax;
mod trust;
mod usages;
#[cfg(test)]
mod usages_tests;

#[cfg(test)]
mod quit_tests;
mod quitting;
#[cfg(test)]
mod save_tests;
#[cfg(test)]
mod tab_menu_tests;

mod status;
#[cfg(test)]
mod status_file_tests;
#[cfg(test)]
mod status_tests;
mod tab_closing;

mod find;
#[cfg(test)]
mod find_tests;
mod popup;
#[cfg(test)]
mod popup_tests;
#[cfg(test)]
mod replace_tests;
mod typescript;
#[cfg(test)]
mod typescript_tests;

#[cfg(test)]
mod caret_tests;
mod editor_commands;

#[cfg(test)]
mod line_tests;

#[cfg(test)]
mod syntax_command_tests;

#[cfg(test)]
mod smart_key_tests;

mod dock;
mod dock_panels;
#[cfg(test)]
mod dock_tests;
mod grid;
mod npm_scripts;
#[cfg(test)]
mod npm_scripts_tests;
mod run;
mod run_dialog;
#[cfg(test)]
mod run_dialog_tests;
mod run_environment;
mod run_panel;
mod run_scenes;
#[cfg(test)]
mod run_tests;
mod services;
#[cfg(test)]
mod services_tests;
mod terminal;
mod terminal_input;
#[cfg(test)]
mod terminal_tests;

mod git;
#[cfg(test)]
mod git_gutter_tests;
#[cfg(test)]
mod git_test_support;
#[cfg(test)]
mod git_tests;
mod hunk_popup;
#[cfg(test)]
mod hunk_popup_tests;

mod git_scenes;
#[doc(hidden)]
pub use fogbow_git::fixture as git_fixture_commands;

#[cfg(test)]
mod git_view_tests;

mod diff_view;
#[cfg(test)]
mod diff_view_tests;
mod merge_view;
#[cfg(test)]
mod merge_view_tests;

#[cfg(test)]
mod vcs_tests;
mod vcs_widget;

mod vcs_sync;

mod clone_dialog;
#[cfg(test)]
mod clone_dialog_tests;

mod commit_panel;
#[cfg(test)]
mod commit_panel_tests;

mod find_preview;
mod find_replace;
mod find_usages;
#[cfg(test)]
mod find_usages_tests;

mod find_window;
mod search_scenes;
mod usages_popup;
#[cfg(test)]
mod usages_popup_tests;

mod search_everywhere;
#[cfg(test)]
mod search_everywhere_tests;

#[cfg(test)]
mod breakpoint_gutter_tests;
mod debug_scenes;

mod debug;
#[cfg(test)]
mod debug_tests;

mod debug_panel;

#[cfg(test)]
mod debug_panel_tests;

mod evaluate_panel;
#[cfg(test)]
mod evaluate_tests;

mod test_runs;
#[cfg(test)]
mod test_runs_tests;

#[cfg(test)]
mod run_lane_tests;

pub mod test_scenes;
mod tests_panel;
#[cfg(test)]
mod tests_panel_tests;

mod test_subject;
#[cfg(test)]
mod test_subject_tests;

mod welcome;
#[cfg(test)]
mod welcome_tests;

pub mod chrome_scenes;

mod refactor;
mod refactor_preview;
mod refactor_scenes;
#[cfg(test)]
mod refactor_test_support;
#[cfg(all(test, target_os = "macos"))]
mod test_support;

mod intentions;
#[cfg(test)]
mod intentions_tests;

mod intention_bulb;
mod rename;

mod eslint_actions;
mod move_dialog;
pub(crate) mod refactor_popup;

mod problems_window;
#[cfg(test)]
mod problems_window_tests;
pub mod quality_scenes;

mod code_quality;
mod project_errors;
#[cfg(all(test, unix))]
mod project_errors_tests;

mod eslint;
#[cfg(all(test, unix))]
mod eslint_tests;
mod quality_edit;

mod reformat;
#[cfg(all(test, unix))]
mod reformat_tests;

#[cfg(all(test, unix))]
mod prettier_tests;

mod optimize_imports;
#[cfg(all(test, unix))]
mod optimize_imports_tests;

mod save_actions;

mod save_actions_status;

#[cfg(test)]
mod json_dialect_tests;

mod breakpoint_popover;
#[cfg(test)]
mod breakpoint_popover_tests;
pub mod breakpoint_scenes;

mod json;
pub mod json_scenes;
#[cfg(test)]
mod json_tests;

mod breakpoints_list;
#[cfg(test)]
mod breakpoints_list_tests;
#[cfg(all(test, unix))]
mod debug_attach_tests;

mod attach_picker;
#[cfg(test)]
mod attach_picker_tests;
mod debug_console;
#[cfg(test)]
mod debug_console_tests;

mod outline;
#[cfg(test)]
mod outline_tests;
mod structure_window;
#[cfg(test)]
mod structure_window_tests;

pub mod nav_scenes;

mod breadcrumbs;
#[cfg(test)]
mod breadcrumbs_tests;

mod code_preview;

mod call_hierarchy;
#[cfg(test)]
mod call_hierarchy_tests;

mod recent_locations;
#[cfg(test)]
mod recent_locations_tests;

#[cfg(test)]
#[path = "../tests/support/lsp_trace.rs"]
mod lsp_trace;

mod inlay_hints;

#[cfg(test)]
mod inlay_hints_tests;

pub mod insight_scenes;

pub mod analysis;
#[cfg(test)]
mod analysis_tests;
mod quick_definition;
#[cfg(test)]
mod quick_definition_tests;
mod type_info;
#[cfg(test)]
mod type_info_tests;

pub mod view_scenes;
#[cfg(test)]
mod view_scenes_tests;

#[cfg(test)]
mod indent_guides_tests;

mod editor_groups;
#[cfg(test)]
mod editor_groups_tests;

mod column;
#[cfg(test)]
mod column_tests;

#[cfg(test)]
mod soft_wrap_tests;

mod soft_wrap;

#[cfg(test)]
mod sticky_lines_tests;

pub mod view_perf;

mod local_history;
#[cfg(test)]
mod local_history_tests;

mod local_history_vcs;

#[cfg(test)]
mod local_history_view_tests;

pub(crate) use diff_view::local_history_view;

pub mod history_run_scenes;

mod owned_popup;

mod local_history_label;
#[cfg(test)]
mod owned_popup_tests;

mod recent_changes;
#[cfg(test)]
mod recent_changes_tests;

mod run_hooks;
mod run_typescript;
#[cfg(test)]
mod run_typescript_tests;

mod compile_typescript;
#[cfg(test)]
mod compile_typescript_tests;

mod tsconfig_chooser;

pub mod install_notice;
#[cfg(test)]
mod install_notice_tests;

mod about;

#[cfg(test)]
mod smart_paste_tests;

mod paste_simple;

mod word_expansion;
#[cfg(test)]
mod word_expansion_tests;

pub mod clipboard_history;
#[cfg(test)]
mod clipboard_history_tests;

#[cfg(target_os = "macos")]
mod pasteboard;

mod paste_history;
#[cfg(test)]
mod paste_history_tests;

mod move_symbol;
#[cfg(test)]
mod move_symbol_tests;

pub mod assist_scenes;
#[cfg(test)]
mod assist_scenes_tests;

mod assist_perf;

#[cfg(test)]
mod held_diagnostics_tests;

mod syntax_errors;
#[cfg(test)]
mod syntax_errors_tests;

#[cfg(test)]
mod analysis_request_tests;

#[cfg(test)]
mod analysis_tools_tests;

mod analysis_status;
#[cfg(test)]
mod analysis_status_tests;

mod analysis_scenes;

mod server_memory;

mod code_style;
#[cfg(test)]
mod code_style_tests;

mod settings_dialog;
#[cfg(test)]
mod settings_dialog_tests;

mod git_window;
#[cfg(test)]
mod git_window_tests;

mod git_log;
#[cfg(test)]
mod git_log_tests;

mod git_history;
#[cfg(test)]
mod git_history_tests;

mod stash_view;
#[cfg(test)]
mod stash_view_tests;

pub use git_scenes::prepare_git_annotate_fixture;
#[cfg(test)]
mod annotate_tests;

mod vcs_operations;
#[cfg(test)]
mod vcs_operations_tests;

mod refactor_gen;
mod refactor_gen_scenes;
mod surround;
#[cfg(test)]
mod surround_tests;

mod postfix;

mod settings_postfix;

mod refactor_gen_perf;

mod generate;
#[cfg(test)]
mod generate_tests;

mod introduce_field;
#[cfg(test)]
mod introduce_field_tests;

mod change_signature;
#[cfg(test)]
mod change_signature_tests;

mod safe_delete;

mod react_refactor;
#[cfg(test)]
mod react_refactor_tests;

pub mod web_perf;
mod web_scenes;
#[cfg(test)]
mod web_scenes_tests;

mod web_lsp;
mod web_settings_page;
mod web_status;

mod web_definition;
#[cfg(test)]
mod web_definition_tests;
mod web_outline;
#[cfg(test)]
mod web_outline_tests;

mod web_completion;
#[cfg(test)]
mod web_completion_tests;
mod web_hover;
#[cfg(test)]
mod web_hover_tests;
mod web_reformat;
#[cfg(test)]
mod web_reformat_tests;

mod color_swatches;
#[cfg(test)]
mod color_swatches_tests;

mod color_picker;
#[cfg(test)]
mod color_picker_tests;

mod tailwind;
#[cfg(test)]
mod tailwind_tests;

mod tailwind_unknown;
#[cfg(test)]
mod tailwind_unknown_tests;

mod stylelint;
#[cfg(test)]
mod stylelint_tests;

mod html_tags;
#[cfg(test)]
mod html_tags_tests;

mod emmet;
#[cfg(test)]
mod emmet_tests;

#[cfg(test)]
mod inline_values_tests;

#[cfg(test)]
mod coverage_gutter_tests;

mod coverage_window;
#[cfg(test)]
mod coverage_window_tests;

pub mod test_debug_scenes;

mod bookmarks;
#[cfg(test)]
mod bookmarks_tests;

mod nav_workbench_scenes;

mod bookmark_popups;
#[cfg(test)]
mod bookmark_popups_tests;

mod bookmarks_window;
#[cfg(test)]
mod bookmarks_window_tests;

mod todo_window;
#[cfg(test)]
mod todo_window_tests;

mod navigation_bar;
#[cfg(test)]
mod navigation_bar_tests;

mod scratch;
#[cfg(test)]
mod scratch_tests;

mod code_vision;
#[cfg(test)]
mod code_vision_tests;

mod view_mode;
#[cfg(test)]
mod view_mode_tests;

mod quick_switch;
#[cfg(test)]
mod quick_switch_tests;

#[cfg(test)]
#[path = "framework_lsp/fake_server_tests.rs"]
mod fake_server_tests;
pub mod frameworks_perf;
mod frameworks_scenes;
#[cfg(test)]
mod frameworks_scenes_tests;
mod frameworks_settings_page;

mod framework_lsp;

mod angular;
mod angular_run;
#[cfg(test)]
mod angular_run_tests;
mod file_watchers;
#[cfg(test)]
mod file_watchers_tests;
mod framework_definition;
mod sfc_outline;
mod sveltekit_routes;
mod vue_bridge;

mod settings_watchers;
#[cfg(test)]
mod settings_watchers_tests;

#[cfg(test)]
mod legacy_config_tests;
mod scope_picker;
#[cfg(test)]
mod scope_picker_tests;
mod scopes;
pub mod scopes_perf;
pub mod scopes_scenes;
#[cfg(test)]
mod scopes_scenes_tests;
#[cfg(test)]
mod scopes_tests;
mod settings_scopes;
#[cfg(test)]
mod settings_scopes_tests;

mod file_watchers_status;
#[cfg(test)]
mod file_watchers_status_tests;

mod background_tasks;
#[cfg(test)]
mod background_tasks_tests;
mod keep_awake;
mod ports;
mod status_items;
mod status_items_scenes;
#[cfg(test)]
mod status_items_tests;
mod status_popover;

mod aliases;
#[cfg(test)]
mod aliases_tests;

mod npm_hints;
#[cfg(test)]
mod npm_hints_tests;

mod dependency_audit;
#[cfg(test)]
mod dependency_audit_tests;

mod python;
mod python_definition;
#[cfg(test)]
mod python_definition_tests;
#[cfg(test)]
#[path = "python_lsp/fake_server_tests.rs"]
mod python_fake_server_tests;
mod python_lsp;
#[cfg(test)]
mod python_lsp_tests;
mod python_reformat;
pub mod python_scenes;
#[cfg(test)]
mod python_scenes_tests;
mod python_status;
#[cfg(test)]
mod python_status_tests;
#[cfg(test)]
mod python_test_support;

mod python_run;

mod python_tests;

mod python_debug;
mod python_outline;
#[cfg(test)]
mod python_outline_tests;

pub mod python_perf;
mod python_settings_page;

mod rust_scenes;
#[cfg(test)]
mod rust_scenes_tests;

mod rust_lsp;
#[cfg(test)]
mod rust_lsp_tests;

mod rust_settings_page;
#[cfg(test)]
mod rust_settings_page_tests;

mod cargo_run;
#[cfg(test)]
mod cargo_run_tests;

pub mod rust_perf;

mod agent_chat;
mod agent_chat_bridge;
#[cfg(test)]
mod agent_chat_tests;

mod agent_chat_cards;
mod agent_chat_composer;
mod agent_chat_fs;
mod agent_chat_list;
mod agent_chat_mention;
mod agent_chat_sessions;
mod agent_settings_page;
#[cfg(test)]
mod agent_settings_page_tests;
mod markdown_view;

pub mod agent_chat_scenes;
#[cfg(test)]
mod agent_chat_scenes_tests;
