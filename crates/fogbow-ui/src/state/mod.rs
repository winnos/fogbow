//! Application state independent of the rendering toolkit.
pub mod actions;
pub mod anchored;
pub mod find;
pub mod focus;
pub mod fuzzy;
pub mod hover;
pub mod scenes;
pub mod theme;

pub mod menus;

pub mod tooltip;

#[cfg(any(target_os = "macos", test))]
pub(crate) mod titlebar;

pub mod tree;

pub mod measurement;

pub mod stripe;

pub mod dialog;
pub mod documents;

pub mod menu;

pub mod toolbar;

pub mod editor;
pub mod folds;

pub(crate) mod file_ops;
pub mod file_policy;

pub mod diagnostics;
pub mod input;
pub mod keymap;
pub mod line_input;
pub mod lsp;
pub mod markdown;
pub mod navigation;
pub mod popup;
pub mod problems;
pub mod recent;
pub mod recent_projects;
pub mod requests;
pub mod settings;
pub(crate) mod settings_write;
pub mod signature;
pub mod snippet;
pub mod status;
pub mod syntax;
pub mod trust;
pub(crate) mod typescript;
pub mod usages;

pub mod occurrences;

pub mod clipboard;
pub mod completion;
pub mod completion_accept;
#[cfg(test)]
mod legacy_clipboard_tests;

pub mod expand;

pub mod brackets;

pub mod pairs;

pub mod indent;

pub mod symbols;

pub mod dock;

pub mod label;
pub(crate) mod npm_scripts;
pub(crate) mod run_environment;
pub(crate) mod runs;
pub mod terminal;
pub mod terminal_keys;

pub mod run_configs;
pub mod run_dialog;
pub(crate) mod services;
pub(crate) mod url_scan;

pub mod git;
pub mod git_markers;

pub mod diff_view;
pub mod git_view;
pub mod merge;

pub mod vcs;

pub mod clone_dialog;

pub mod commit;

pub mod find_masks;
pub mod find_results;
pub mod find_usages;
pub mod search_everywhere;

pub mod debug;
pub mod virtual_tree;

pub(crate) mod evaluate;
pub mod test_runs;
pub mod test_subject;

pub mod breakpoints;
pub mod breakpoints_list;
pub mod dock_layout;
pub mod json;
pub mod welcome;

pub mod refactor;
pub mod refactor_scenes;

pub(crate) mod intentions;

pub(crate) mod intention_bulb;

pub(crate) mod rename;

pub(crate) mod move_dialog;
pub(crate) mod refactor_menu;

pub mod problems_window;
pub mod quality_scenes;

pub mod project_problems;

pub(crate) mod eslint;
pub(crate) mod quality_edit;

pub(crate) mod reformat;

pub(crate) mod debug_console;
pub(crate) mod save_actions;

pub(crate) mod inspector_offer;

pub mod outline;
pub mod structure;

pub mod call_hierarchy;

pub mod recent_locations;

pub mod inlay_hints;
pub mod quick_definition;
pub mod type_info;

pub mod indent_guides;

pub mod editor_groups;

pub mod column;

pub mod wrap;

pub mod sticky;

pub mod local_history;

pub(crate) mod history_run_menu;

pub mod history_run_scenes;

pub mod recent_changes;

pub(crate) mod tsconfig;

pub(crate) mod install_notice;

pub const BRAND_MARK_PATH: &str = "brand/fogbow-mark.svg";

pub mod smart_paste;

pub mod word_expansion;

pub mod clipboard_history;

pub mod clipboard_store;

pub mod paste_history;

pub mod move_symbol;

pub mod analysis;
pub mod analysis_store;
pub mod server_memory;

pub mod code_style;

mod style_sync;

pub mod settings_dialog;

pub mod git_window;

pub mod git_log;

pub mod git_history;

pub mod stash;

pub mod annotate;
pub mod git_dates;

pub mod vcs_operations;

pub mod refactor_gen_scenes;
pub mod surround;

pub mod postfix;

pub mod generate;
pub mod override_members;

pub mod introduce_field;

pub mod change_signature;

pub mod safe_delete;

pub mod react_refactor;

pub mod web_scenes;

pub(crate) mod web_lsp;

pub mod css_definitions;

pub(crate) mod color_swatches;

pub(crate) mod color_picker;

pub(crate) mod tailwind;
pub mod tailwind_unknown;

pub(crate) mod stylelint;

pub(crate) mod html_tags;

pub(crate) mod browser_debug;

pub mod inline_values;

pub mod coverage;

pub mod test_debug_scenes;

pub(crate) mod bookmark_picker;
pub(crate) mod bookmarks;
pub(crate) mod bookmarks_window;
pub(crate) mod navigation_bar;
pub mod scratch;
pub(crate) mod todo;

pub(crate) mod code_vision;

pub(crate) mod view_mode;

pub(crate) mod quick_switch;
pub(crate) mod sfc_syntax;

pub(crate) mod aliases;
pub(crate) mod file_watchers;
pub(crate) mod framework_detect;
pub(crate) mod npm_hints;
pub mod scopes;
pub(crate) mod settings_watchers;
pub(crate) mod sveltekit;
pub(crate) mod vue_bridge;

pub mod frameworks_scenes;

pub(crate) mod background_tasks;
pub mod keep_awake;
pub(crate) mod ports;
pub(crate) mod status_items;

pub(crate) mod python;
pub mod python_scenes;

pub(crate) mod python_indent;

pub mod rust_scenes;
pub mod rust_settings;

pub mod agent_chat;

pub mod agent_chat_scenes;
