use crate::tooltip::TooltipHost;
use crate::tree::{OpenFileRequest, ProjectTree, TreeScene};
use crate::{
    actions, specimen,
    state::{
        actions::{ActionContext, ActionId},
        dock::{Docks, ToolWindowId},
        focus::{FocusRegion, FocusState},
        typescript::Source as TypeScriptSource,
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{prelude::*, *};
use std::path::PathBuf;
use std::{sync::Arc, time::Duration};

/// Startup and live reload use the same whole-file validation path.
pub fn read_settings(
    directory: &std::path::Path,
) -> Result<crate::state::settings::Settings, tempest_project::jsonc::ConfigError> {
    let source = match std::fs::read_to_string(directory.join("settings.json")) {
        Ok(source) => Some(source),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            return Err(tempest_project::jsonc::ConfigError::at(
                "settings.json",
                "",
                0,
                error.to_string(),
            ));
        }
    };
    crate::state::settings::load(
        &crate::state::settings::Settings::default(),
        source.as_deref(),
    )
}

pub fn read_keymap(
    directory: &std::path::Path,
) -> Result<crate::state::keymap::Keymap, tempest_project::jsonc::ConfigError> {
    let source = match std::fs::read_to_string(directory.join("keymap.json")) {
        Ok(source) => Some(source),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            return Err(tempest_project::jsonc::ConfigError::at(
                "keymap.json",
                "",
                0,
                error.to_string(),
            ));
        }
    };
    crate::state::keymap::load(&Default::default(), source.as_deref())
}

pub struct Foundation {
    pub(crate) occurrences: Option<(
        u64,
        u64,
        tempest_text::SelectionSet,
        crate::state::occurrences::Session,
    )>,
    pub(crate) config_directory: Option<PathBuf>,
    pub(crate) dock_persistence: Option<crate::dock::Persistence>,
    pub(crate) config_comment_paths: Option<tempest_syntax::CommentConfigPaths>,
    config_watcher: Option<tempest_project::watch::ConfigWatcher>,
    _config_watch_task: Option<Task<()>>,
    pub(crate) settings: crate::state::settings::Settings,
    pub(crate) settings_error: Option<tempest_project::jsonc::ConfigError>,
    pub(crate) keymap_error: Option<tempest_project::jsonc::ConfigError>,
    config_notes: std::collections::BTreeMap<
        tempest_project::watch::ConfigFile,
        tempest_project::jsonc::ConfigError,
    >,
    pub(crate) focus: FocusState,
    pub(crate) input: crate::input::EditorInput,
    pub(crate) line_input: Option<crate::state::line_input::LineInput>,
    pub(crate) tree_edit: Option<crate::file_ops::InlineEdit>,
    pub(crate) tree_edit_generation: u64,
    pub(crate) pending_trash: Option<crate::file_ops::PendingTrash>,
    pub(crate) file_operation: bool,
    pub(crate) trash_documents: Vec<crate::state::documents::DocumentId>,
    pub(crate) rename_destination: Option<crate::file_ops::RenameDestination>,
    pub(crate) rename_conflicts: std::collections::HashSet<crate::state::documents::DocumentId>,
    #[cfg(test)]
    pub(crate) test_trash_directory: Option<PathBuf>,
    #[cfg(test)]
    pub(crate) test_trash_gate: Option<futures::channel::oneshot::Receiver<()>>,
    #[cfg(test)]
    pub(crate) test_after_rename: Option<fn(&std::path::Path)>,
    #[cfg(test)]
    pub(crate) test_rename_gate: Option<futures::channel::oneshot::Receiver<()>>,
    #[cfg(test)]
    pub(crate) test_before_settings_publish: Option<fn(&std::path::Path)>,
    pub(crate) find: Option<crate::state::find::FindBar>,
    #[cfg(test)]
    pub(crate) find_gate: Option<crate::find::FindGate>,
    pub(crate) focus_handle: FocusHandle,
    specimen: bool,
    font_sample_recorded: bool,
    editor_font: Option<(SharedString, f32, f32)>,
    pub(crate) dialog: Option<crate::state::dialog::Dialog>,
    pub(crate) run_configs: crate::state::run_configs::Configs,
    pub(crate) run_config_error: Option<crate::state::run_configs::Invalid>,
    pub(crate) run_selector_scene: bool,
    pub(crate) run_config_packages: Vec<tempest_run::Package>,
    pub(crate) run_config_load: Option<Task<()>>,
    pub(crate) run_config_file: Option<tempest_run::ConfigurationFile>,
    pub(crate) run_dialog: Option<crate::run_dialog::Form>,
    pub(crate) pending_project: Option<crate::project_switch::SwitchTarget>,
    pub(crate) project_prompt_open: bool,
    pub(crate) diagnostic_hover: crate::state::diagnostics::Hover,
    pub(crate) hover_documentation: crate::state::hover::Hover,
    pub(crate) hover_request: Option<Task<()>>,
    pub(crate) usage: crate::state::usages::Controller,
    pub(crate) usage_request: Option<Task<()>>,
    pub(crate) usage_timer: Option<Task<()>>,
    pub(crate) signature: crate::state::signature::Signature,
    pub(crate) completion_ui: crate::completion::Controller,
    pub(crate) signature_request: Option<Task<()>>,
    pub(crate) signature_cancel: Option<tokio::sync::oneshot::Sender<()>>,
    pub(crate) signature_scroll: ScrollHandle,
    pub(crate) hover_scroll: ScrollHandle,
    pub(crate) hover_window_active: bool,
    _hover_activation: Subscription,
    pub(crate) diagnostic_targets: Vec<crate::state::diagnostics::Target>,
    pub(crate) diagnostic_card_bounds: std::rc::Rc<std::cell::Cell<crate::state::tooltip::Rect>>,
    pub(crate) definition_scene: crate::navigation::DefinitionScene,
    pub(crate) definition_pending: usize,
    pub(crate) history: crate::state::navigation::History,
    pub(crate) history_pending: bool,
    pub(crate) save_batch: Option<crate::state::documents::SaveBatch>,
    pub(crate) close_targets: Option<Vec<crate::state::documents::DocumentId>>,
    pub(crate) quit_started: bool,
    _app_quit: Subscription,
    pub(crate) navigation: crate::state::navigation::Navigation,
    pub(crate) lsp_environment: crate::state::lsp::Environment,
    pub(crate) lsp_shutdown_started: bool,
    pub(crate) lsp_epoch: u64,
    pub(crate) lsp_restart_running: bool,
    pub(crate) lsp_tsdk_restart_pending: bool,
    pub(crate) lsp_session: Option<crate::state::lsp::Session>,
    pub(crate) lsp_status: crate::state::lsp::Status,
    pub(crate) lsp_attached: std::collections::HashMap<
        crate::state::documents::DocumentId,
        tempest_project::DocumentKey,
    >,
    pub(crate) lsp_versions: std::collections::HashMap<
        (
            tempest_lsp::lifecycle::ServerId,
            tempest_project::DocumentKey,
        ),
        (u64, i32),
    >,
    pub(crate) folder_trust: Option<crate::state::trust::FolderTrust>,
    pub(crate) documents: crate::state::documents::Documents,
    pub(crate) problems: std::rc::Rc<std::cell::RefCell<crate::state::problems::Cache>>,
    pub(crate) hovered_tab: Option<(
        crate::state::editor_groups::GroupId,
        crate::state::documents::DocumentId,
    )>,
    pub(crate) project_root: Option<PathBuf>,
    pub(crate) canonical_file_operation_root: Option<PathBuf>,
    pub(crate) tooltips: TooltipHost,
    pub(crate) project: Option<Entity<ProjectTree>>,
    project_ignore: Option<Arc<tempest_project::IgnoreMatcher>>,
    reveal_candidate: Option<(crate::state::documents::DocumentId, PathBuf)>,
    reveal_rules_changed: bool,
    can_reveal: bool,
    active_reveal: Option<u64>,
    pub(crate) menu: Option<crate::menu::Session>,
    pub(crate) popup: Option<crate::popup::Session>,
    pub(crate) popup_action: Option<ActionId>,
    pub(crate) popup_generation: u64,
    pub(crate) file_index_generation: u64,
    pub(crate) popup_match_generation: u64,
    pub(crate) quick_open_index: Option<std::sync::Arc<crate::state::popup::Files>>,
    pub(crate) scopes: crate::state::scopes::Registry,
    pub(crate) scope_host: crate::scopes::Host,
    pub(crate) menu_target: Option<crate::tree::ContextMenuRequest>,
    pub(crate) tab_bounds: std::rc::Rc<
        std::cell::RefCell<
            std::collections::HashMap<
                crate::state::documents::DocumentId,
                crate::state::tooltip::Rect,
            >,
        >,
    >,
    pub(crate) tab_menu_target: Option<crate::state::documents::DocumentId>,
    pub(crate) menu_generation: usize,
    pub(crate) project_menu_target: bool,
    pub(crate) run_menu_target: bool,
    pub(crate) run_widget_bounds: std::rc::Rc<std::cell::Cell<crate::state::tooltip::Rect>>,
    pub(crate) project_widget_bounds: std::rc::Rc<std::cell::Cell<crate::state::tooltip::Rect>>,
    pub(crate) dock: Docks,
    pub(crate) terminal: Option<Entity<crate::terminal::TerminalPanel>>,
    pub(crate) terminal_environment: crate::terminal::Environment,
    pub(crate) runs: crate::run::RunPanel,
    pub(crate) npm_scripts: crate::npm_scripts::Panel,
    pub(crate) services: crate::services::Panel,
    pub(crate) run_environment: Option<std::ffi::OsString>,
    pub(crate) terminal_scene: Option<crate::state::scenes::Step>,
    pub(crate) project_switch_waiting: bool,
    pub(crate) child_exits: Vec<futures::future::BoxFuture<'static, ()>>,
    pub(crate) document_scene: Option<bool>,
    pub(crate) document_scene_ready: bool,
    pub(crate) git: crate::git::Host,
    pub(crate) hunk_popup: Option<crate::hunk_popup::HunkPopup>,
    pub(crate) diff: crate::diff_view::Host,
    pub(crate) merge: crate::merge_view::Host,
    pub(crate) vcs: crate::vcs_widget::Widget,
    pub(crate) clone_dialog: Option<crate::clone_dialog::Form>,
    pub(crate) commit: crate::commit_panel::Host,
    pub(crate) cloned_project: Option<PathBuf>,
    pub(crate) find_window: crate::find_window::Host,
    pub(crate) find_window_scene_started: bool,
    pub(crate) debug: crate::debug::Host,
    pub(crate) tests: crate::test_runs::Host,
    pub(crate) tests_panel: crate::tests_panel::Panel,
    pub(crate) coverage_window: crate::coverage_window::Panel,
    pub(crate) agent_chat: crate::agent_chat::Panel,
    pub(crate) test_subject_notice: Option<(u64, Task<()>)>,
    pub(crate) welcome: Option<crate::welcome::Welcome>,
    pub(crate) workspace_history: crate::state::refactor::WorkspaceHistory,
    pub(crate) refactor: crate::refactor::RefactorState,
    pub(crate) intentions: Option<crate::intentions::IntentionsPopup>,
    pub(crate) intentions_eslint: crate::intentions::IntentionsEslint,
    pub(crate) intention_bulb: crate::intention_bulb::IntentionBulb,
    pub(crate) rename: crate::rename::Rename,
    pub(crate) move_dialog: Option<crate::move_dialog::Form>,
    pub(crate) tree_import_notice: Option<Task<()>>,
    #[cfg(test)]
    pub(crate) test_before_tree_rename: Option<fn(&std::path::Path)>,
    pub(crate) problems_window: crate::problems_window::ProblemsWindow,
    pub(crate) code_quality: crate::code_quality::CodeQuality,
    pub(crate) save_actions: std::collections::HashMap<
        crate::state::documents::DocumentId,
        crate::state::save_actions::State<crate::save_actions::Run>,
    >,
    pub(crate) breakpoint_popover: Option<crate::breakpoint_popover::BreakpointPopover>,
    pub(crate) json: crate::json::Host,
    pub(crate) outline: crate::outline::Host,
    pub(crate) breadcrumbs: crate::breadcrumbs::Breadcrumbs,
    pub(crate) structure: crate::structure_window::StructureWindow,
    pub(crate) call_hierarchy: crate::call_hierarchy::CallHierarchy,
    pub(crate) recent_locations: Option<crate::recent_locations::Session>,
    pub(crate) inlay: crate::inlay_hints::Host,
    pub(crate) type_info: crate::state::type_info::TypeInfo,
    pub(crate) type_info_request: Option<crate::type_info::Pending>,
    pub(crate) quick_definition: Option<crate::quick_definition::Popup>,
    pub(crate) complete_after_accept: Option<crate::completion::CompleteAfterAccept>,
    pub(crate) editor_aids_enabled: bool,
    pub(crate) editor_panes: crate::editor_groups::Panes,
    pub(crate) pending_opened_folder: Option<PathBuf>,
    pub(crate) word_expansion: Option<crate::state::word_expansion::Session>,
    pub(crate) paste_history: Option<crate::paste_history::Session>,
    pub(crate) move_symbol: Option<crate::move_symbol::Session>,
    pub(crate) analysis: crate::analysis::Host,
    pub(crate) syntax_errors: crate::syntax_errors::Host,
    pub(crate) analysis_status: crate::analysis_status::Status,
    pub(crate) server_memory: crate::server_memory::Host,
    pub(crate) code_style: crate::code_style::Host,
    pub(crate) settings_dialog: Option<crate::state::settings_dialog::SettingsDialog>,
    pub(crate) agent_settings_discovery: Option<crate::agent_settings_page::AgentSettingsDiscovery>,
    pub(crate) agent_settings_scroll: gpui::ScrollHandle,
    pub(crate) refactor_gen: crate::refactor_gen::State,
    pub(crate) color_picker: Option<crate::color_picker::ColorPicker>,
    pub(crate) web_lsp: crate::web_lsp::Host,
    pub(crate) css_definitions: Option<std::sync::Arc<crate::state::css_definitions::Index>>,
    pub(crate) bookmarks: Option<tempest_bookmarks::BookmarkStore>,
    pub(crate) bookmark_discards: std::collections::HashMap<PathBuf, Task<()>>,
    pub(crate) bookmark_notice: Option<(PathBuf, String, Task<()>)>,
    pub(crate) bookmarks_window: crate::bookmarks_window::Panel,
    pub(crate) todo_window: crate::todo_window::Panel,
    pub(crate) navigation_bar: crate::navigation_bar::NavigationBar,
    pub(crate) scratches_root: Option<PathBuf>,
    pub(crate) scratch_create: Option<Task<()>>,
    pub(crate) view_mode: crate::state::view_mode::ViewModeState,
    pub(crate) native_fullscreen: crate::view_mode::NativeFullscreen,
    pub(crate) code_vision: crate::code_vision::Host,
    pub(crate) alias_cache: crate::state::aliases::AliasCache,
    pub(crate) alias_settings_scroll: gpui::ScrollHandle,
    pub(crate) file_watchers: crate::file_watchers::FileWatchers,
    pub(crate) watcher_settings_scroll: crate::settings_watchers::WatcherSettingsScroll,
    pub(crate) scope_settings_scroll: gpui::UniformListScrollHandle,
    pub(crate) angular_targets: Vec<tempest_run::AngularTarget>,
    pub(crate) npm_hints: crate::npm_hints::Host,
    pub(crate) angular_run_refresh: crate::angular::RunTargetRefresh,
    pub(crate) status_items: crate::status_items::Widget,
    pub(crate) python: crate::python::Host,
    pub(crate) cargo_run: crate::cargo_run::CargoRun,
}

impl Foundation {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        let agent_composer_focus = cx.focus_handle();
        cx.on_blur(&agent_composer_focus, window, |this, _, cx| {
            this.blur_agent_chat_composer();
            cx.notify();
        })
        .detach();
        window.focus(&focus_handle, cx);
        cx.on_blur(&focus_handle, window, |this, window, cx| {
            this.cancel_symbol_rename(cx);
            this.deactivate_dock_panel(window, cx);
            this.commit_run_dialog_mark(window, cx);
        })
        .detach();
        cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                this.blur_agent_chat_composer();
                this.cancel_symbol_rename(cx);
                this.deactivate_dock_panel(window, cx);
                this.commit_run_dialog_mark(window, cx);
            }
        })
        .detach();
        cx.on_blur(&focus_handle, window, |this, _, _| {
            this.end_word_expansion()
        })
        .detach();
        cx.observe_window_activation(window, |this, window, _| {
            if !window.is_window_active() {
                this.end_word_expansion();
            }
        })
        .detach();
        cx.observe_window_activation(window, |_, window, cx| {
            if window.is_window_active() {
                crate::clipboard_history::sync(cx);
            }
        })
        .detach();
        cx.observe_window_bounds(window, Self::sync_view_mode)
            .detach();
        let mut settings_viewport_size = window.viewport_size();
        cx.observe_window_bounds(window, move |this, window, cx| {
            let size = window.viewport_size();
            if size != settings_viewport_size {
                settings_viewport_size = size;
                this.reveal_settings_page(cx);
            }
        })
        .detach();
        cx.observe_window_activation(window, |this, window, cx| {
            this.sync_view_mode_menu(window, cx);
        })
        .detach();
        let app_quit = cx.on_app_quit(|this, cx| {
            crate::keep_awake::release(cx);
            this.flush_dock_layout();
            this.flush_analysis();
            let mut exits = std::mem::take(&mut this.child_exits);
            exits.extend(this.kill_child_processes(cx));
            this.flush_agent_chat();
            if let Some(session) = this.take_language_server_for_shutdown() {
                exits.push(Box::pin(session.shutdown()));
            }
            exits.extend(
                this.take_web_language_servers_for_shutdown()
                    .into_iter()
                    .map(|session| Box::pin(session.shutdown()) as _),
            );
            crate::project_switch::block_on_exits(exits, crate::project_switch::EXIT_LIMIT);
            async {}
        });
        // The platform can retain the terminal input handler after the workbench is released.
        let workbench = cx.entity_id();
        cx.on_release(move |this, cx| {
            crate::keep_awake::forget(workbench, cx);
            drop(this.kill_child_processes(cx));
        })
        .detach();
        crate::search_everywhere::preserve_pending_shift_release(window, cx);
        let mut shell = Self {
            problems: Default::default(),
            occurrences: None,
            config_directory: None,
            dock_persistence: None,
            config_comment_paths: None,
            config_watcher: None,
            _config_watch_task: None,
            settings: Default::default(),
            settings_error: None,
            keymap_error: None,
            config_notes: Default::default(),
            focus: FocusState::default(),
            input: crate::input::EditorInput::new(cx.background_executor().now()),
            line_input: None,
            tree_edit: None,
            tree_edit_generation: 0,
            pending_trash: None,
            file_operation: false,
            trash_documents: Vec::new(),
            rename_destination: None,
            rename_conflicts: Default::default(),
            #[cfg(test)]
            test_trash_directory: None,
            #[cfg(test)]
            test_trash_gate: None,
            #[cfg(test)]
            test_after_rename: None,
            #[cfg(test)]
            test_rename_gate: None,
            #[cfg(test)]
            test_before_settings_publish: None,
            find: None,
            #[cfg(test)]
            find_gate: None,
            focus_handle,
            specimen: false,
            font_sample_recorded: false,
            editor_font: None,
            document_scene: None,
            document_scene_ready: false,
            dialog: None,
            run_configs: Default::default(),
            run_config_error: None,
            run_selector_scene: false,
            run_config_packages: Vec::new(),
            run_config_load: None,
            run_config_file: None,
            run_dialog: None,
            pending_project: None,
            project_prompt_open: false,
            folder_trust: None,
            lsp_environment: Default::default(),
            navigation: Default::default(),
            history: Default::default(),
            history_pending: false,
            save_batch: None,
            close_targets: None,
            quit_started: false,
            _app_quit: app_quit,
            definition_pending: 0,
            definition_scene: Default::default(),
            diagnostic_hover: Default::default(),
            hover_documentation: Default::default(),
            hover_request: None,
            usage: Default::default(),
            usage_request: None,
            usage_timer: None,
            signature: Default::default(),
            completion_ui: Default::default(),
            signature_request: None,
            signature_cancel: None,
            signature_scroll: ScrollHandle::new(),
            hover_scroll: ScrollHandle::new(),
            hover_window_active: window.is_window_active(),
            _hover_activation: cx.observe_window_activation(window, |_, _, cx| cx.notify()),
            diagnostic_targets: Vec::new(),
            diagnostic_card_bounds: Default::default(),
            lsp_session: None,
            lsp_shutdown_started: false,
            lsp_epoch: 0,
            lsp_restart_running: false,
            lsp_tsdk_restart_pending: false,
            lsp_status: Default::default(),
            lsp_attached: Default::default(),
            lsp_versions: Default::default(),
            documents: Default::default(),
            hovered_tab: None,
            project_root: None,
            canonical_file_operation_root: None,
            project: None,
            project_ignore: None,
            reveal_candidate: None,
            reveal_rules_changed: false,
            can_reveal: false,
            active_reveal: None,
            menu: None,
            popup: None,
            popup_action: None,
            popup_generation: 0,
            file_index_generation: 0,
            popup_match_generation: 0,
            quick_open_index: None,
            scopes: Default::default(),
            scope_host: Default::default(),
            menu_target: None,
            tab_menu_target: None,
            tab_bounds: Default::default(),
            menu_generation: 0,
            project_menu_target: false,
            run_menu_target: false,
            run_widget_bounds: Default::default(),
            project_widget_bounds: Default::default(),
            dock: Docks::new(
                cx.global::<ThemeAdapter>().scales.metric.tree_width_default,
                cx.global::<ThemeAdapter>()
                    .scales
                    .metric
                    .dock_height_default,
            )
            .with_agent_chat_width(
                cx.global::<ThemeAdapter>()
                    .scales
                    .metric
                    .agent_chat_dock_width,
            ),
            terminal: None,
            terminal_environment: Default::default(),
            runs: Default::default(),
            npm_scripts: Default::default(),
            services: Default::default(),
            run_environment: None,
            terminal_scene: None,
            project_switch_waiting: false,
            child_exits: Vec::new(),
            tooltips: TooltipHost::new(cx.global::<ThemeAdapter>().scales.motion.tooltip_delay_ms),
            git: Default::default(),
            hunk_popup: None,
            diff: Default::default(),
            merge: Default::default(),
            vcs: Default::default(),
            clone_dialog: None,
            commit: Default::default(),
            cloned_project: None,
            find_window: Default::default(),
            find_window_scene_started: false,
            debug: crate::debug::Host::new(cx),
            tests: Default::default(),
            tests_panel: crate::tests_panel::Panel::new(cx),
            coverage_window: Default::default(),
            agent_chat: crate::agent_chat::Panel::new(agent_composer_focus),
            test_subject_notice: None,
            welcome: None,
            workspace_history: Default::default(),
            refactor: Default::default(),
            intentions: None,
            intentions_eslint: Default::default(),
            intention_bulb: Default::default(),
            rename: Default::default(),
            move_dialog: None,
            tree_import_notice: None,
            #[cfg(test)]
            test_before_tree_rename: None,
            problems_window: Default::default(),
            code_quality: Default::default(),
            save_actions: Default::default(),
            breakpoint_popover: None,
            json: Default::default(),
            outline: Default::default(),
            breadcrumbs: Default::default(),
            structure: crate::structure_window::StructureWindow::new(cx),
            call_hierarchy: Default::default(),
            recent_locations: None,
            inlay: Default::default(),
            type_info: Default::default(),
            type_info_request: None,
            quick_definition: None,
            complete_after_accept: None,
            editor_aids_enabled: true,
            editor_panes: Default::default(),
            pending_opened_folder: None,
            word_expansion: None,
            paste_history: None,
            move_symbol: None,
            analysis: Default::default(),
            syntax_errors: Default::default(),
            analysis_status: Default::default(),
            server_memory: crate::server_memory::Host::new(),
            code_style: Default::default(),
            settings_dialog: None,
            agent_settings_discovery: None,
            agent_settings_scroll: gpui::ScrollHandle::new(),
            refactor_gen: crate::refactor_gen::State::default(),
            color_picker: None,
            web_lsp: Default::default(),
            css_definitions: None,
            bookmarks: None,
            bookmark_discards: Default::default(),
            bookmark_notice: None,
            bookmarks_window: Default::default(),
            todo_window: Default::default(),
            navigation_bar: Default::default(),
            scratches_root: None,
            scratch_create: None,
            view_mode: Default::default(),
            native_fullscreen: Default::default(),
            code_vision: Default::default(),
            alias_cache: Default::default(),
            alias_settings_scroll: Default::default(),
            file_watchers: Default::default(),
            watcher_settings_scroll: Default::default(),
            scope_settings_scroll: gpui::UniformListScrollHandle::new(),
            angular_targets: Vec::new(),
            npm_hints: Default::default(),
            angular_run_refresh: Default::default(),
            status_items: Default::default(),
            python: Default::default(),
            cargo_run: Default::default(),
        };
        let weak = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            if weak
                .read_with(cx, |this, _| this.clone_dialog.is_some())
                .unwrap_or(false)
            {
                return false;
            }
            if weak
                .update(cx, |this, cx| this.warn_git_operation_on_quit(cx))
                .unwrap_or(false)
            {
                return false;
            }
            let _ = weak.update(cx, |this, cx| {
                this.cancel_symbol_rename(cx);
                this.quit_when_refactor_idle(cx)
            });
            false
        });
        shell.show_shell(cx);
        shell
    }

    pub fn with_settings(
        window: &mut Window,
        cx: &mut Context<Self>,
        directory: PathBuf,
        settings: Result<crate::state::settings::Settings, tempest_project::jsonc::ConfigError>,
    ) -> Self {
        let mut view = Self::new(window, cx);
        view.config_comment_paths = Some(tempest_syntax::CommentConfigPaths::new(&directory));
        view.config_directory = Some(directory.clone());
        view.scratches_root = Some(crate::state::scratch::directory(&directory));
        let identities = cx
            .background_executor()
            .spawn(async move { tempest_syntax::CommentConfigPaths::resolve(&directory) });
        cx.spawn(async move |this, cx| {
            let paths = identities.await;
            let _ = this.update(cx, |this, cx| {
                if this.config_directory.as_deref() == Some(paths.directory()) {
                    this.config_comment_paths = Some(paths);
                    cx.notify();
                }
            });
        })
        .detach();
        view.keymap_error = actions::keymap_error(cx);
        view.apply_settings(settings, cx);
        view.watch_settings(cx);
        view
    }

    fn watch_settings(&mut self, cx: &mut Context<Self>) {
        use futures::StreamExt;
        use tempest_project::watch::{ConfigFile, ConfigWatcher};
        let Some(directory) = self.config_directory.clone() else {
            return;
        };
        let (sender, mut receiver) = futures::channel::mpsc::unbounded();
        let watched_directory = directory.clone();
        let identity_sender = sender.clone();
        let watcher = ConfigWatcher::with_identity_poll(
            &directory,
            move |event| match event {
                Ok(files) => {
                    let settings = files
                        .contains(&ConfigFile::Settings)
                        .then(|| read_settings(&watched_directory));
                    let keymap = files
                        .contains(&ConfigFile::Keymap)
                        .then(|| read_keymap(&watched_directory));
                    let paths = tempest_syntax::CommentConfigPaths::resolve(&watched_directory);
                    let _ = sender.unbounded_send((settings, keymap, None, Some(paths)));
                }
                Err(error) => {
                    let _ = sender.unbounded_send((None, None, Some(error), None));
                }
            },
            config_identity_poll(move |paths| {
                let _ = identity_sender.unbounded_send((None, None, None, Some(paths)));
            }),
        );
        match watcher {
            Ok(watcher) => self.config_watcher = Some(watcher),
            Err(error) => {
                self.settings_error = Some(tempest_project::jsonc::ConfigError::at(
                    "settings.json",
                    "",
                    0,
                    format!("Could not watch configuration: {error}"),
                ));
                cx.notify();
                return;
            }
        }
        // The worker sends an initial snapshot only after registration succeeds.
        self._config_watch_task = Some(cx.spawn(async move |this, cx| {
            while let Some((settings, keymap, error, paths)) = receiver.next().await {
                if this
                    .update(cx, |this, cx| {
                        if let Some(paths) = paths {
                            this.config_comment_paths = Some(paths);
                        }
                        this.apply_configuration((settings, keymap, error), cx);
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    pub(crate) fn apply_configuration(
        &mut self,
        (settings, keymap, watch_error): (
            Option<Result<crate::state::settings::Settings, tempest_project::jsonc::ConfigError>>,
            Option<Result<crate::state::keymap::Keymap, tempest_project::jsonc::ConfigError>>,
            Option<tempest_project::watch::WatchError>,
        ),
        cx: &mut Context<Self>,
    ) {
        if let Some(error) = watch_error {
            use tempest_project::watch::ConfigFile;
            // Availability notes carry their config filename; they coexist with
            // validation errors and must never replace either file's error.
            if let Some(file) =
                [ConfigFile::Settings, ConfigFile::Keymap]
                    .into_iter()
                    .find(|file| {
                        error
                            .paths
                            .iter()
                            .any(|path| path == std::path::Path::new(file.name()))
                    })
            {
                self.config_notes.insert(
                    file,
                    tempest_project::jsonc::ConfigError::at(file.name(), "", 0, error.to_string()),
                );
                cx.notify();
            } else {
                self.apply_settings(
                    Err(tempest_project::jsonc::ConfigError::at(
                        "settings.json",
                        "",
                        0,
                        format!("Could not watch configuration: {error}"),
                    )),
                    cx,
                );
            }
        }
        if let Some(settings) = settings {
            self.apply_settings(settings, cx);
        }
        if let Some(keymap) = keymap {
            self.config_notes
                .remove(&tempest_project::watch::ConfigFile::Keymap);
            self.keymap_error = actions::reload_keymap(keymap, cx).err();
            self.tooltips.hide_on_input();
            cx.notify();
        }
    }

    pub(crate) fn apply_settings(
        &mut self,
        result: Result<crate::state::settings::Settings, tempest_project::jsonc::ConfigError>,
        cx: &mut Context<Self>,
    ) {
        self.config_notes
            .remove(&tempest_project::watch::ConfigFile::Settings);
        match result {
            Ok(settings) => {
                let tsdk_changed = settings.typescript_tsdk != self.settings.typescript_tsdk;
                let tailwind_lint_changed =
                    settings.tailwind_unknown_class != self.settings.tailwind_unknown_class;
                let todo_patterns_changed = settings.todo_patterns != self.settings.todo_patterns;
                crate::theme_adapter::apply_settings(&settings, cx);
                crate::clipboard_history::apply_settings(&settings, cx);
                if self.code_style_settings_changed(&settings) {
                    self.code_style.invalidate_settings();
                }
                let stylelint_changed =
                    settings.stylelint_enabled != self.settings.stylelint_enabled;
                let ruff_changed = settings.ruff_enabled != self.settings.ruff_enabled;
                let framework_settings_changed = crate::framework_lsp::KINDS.map(|kind| {
                    crate::framework_lsp::setting(&settings, kind)
                        != crate::framework_lsp::setting(&self.settings, kind)
                });
                let rust_launch_changed = settings.rust_analyzer_path
                    != self.settings.rust_analyzer_path
                    || settings.rust_analyzer_arguments != self.settings.rust_analyzer_arguments;
                let cargo_features_changed =
                    settings.rust_cargo_features != self.settings.rust_cargo_features;
                let rust_configuration_changed = settings.rust_check_command
                    != self.settings.rust_check_command
                    || cargo_features_changed;
                self.settings = settings;
                self.sync_keep_awake(Some(self.settings.keep_awake_mode), cx);
                self.sync_python_language_server(cx);
                if ruff_changed {
                    self.sync_language_server(cx);
                    self.refresh_python_interpreter_menu(cx);
                }
                if stylelint_changed {
                    self.sync_stylelint(cx);
                }
                self.framework_settings_changed(framework_settings_changed, cx);
                if rust_launch_changed {
                    self.retire_web_language_server(tempest_lsp::web::ServerKind::Rust, cx);
                } else if rust_configuration_changed {
                    self.configure_rust_language_server();
                }
                if cargo_features_changed && !self.cargo_run.workspaces.is_empty() {
                    self.refresh_open_cargo_run_menu(cx);
                }
                if tailwind_lint_changed {
                    self.sync_tailwind_unknown_classes(cx);
                }
                crate::analysis::set_menu_check(
                    ActionId::ToggleNavigationBar,
                    self.settings.navigation_bar_enabled,
                    cx,
                );
                self.settings_error = None;
                if tsdk_changed && self.lsp_session.is_some() {
                    self.lsp_tsdk_restart_pending = true;
                    self.restart_for_pending_tsdk(cx);
                }
                if todo_patterns_changed {
                    self.todo_project_rescan(cx);
                }
                self.sync_npm_policy();
            }
            Err(error) => self.settings_error = Some(error),
        }
        cx.notify();
    }

    fn open_settings(&mut self, cx: &mut Context<Self>) {
        self.open_configuration("settings.json", crate::state::settings::default_file(), cx);
    }

    fn open_keymap(&mut self, cx: &mut Context<Self>) {
        self.open_configuration("keymap.json", String::from(
            "// User key bindings, applied over the defaults.\n// Actions use table identifiers; null removes a key.\n// Example: {\"key\":\"cmd-j\",\"action\":\"GoToFile\"}\n// Chord example: {\"key\":\"cmd-k cmd-s\",\"action\":\"Save\"}\n[\n]\n"
        ), cx);
    }

    fn open_configuration(&mut self, file: &'static str, defaults: String, cx: &mut Context<Self>) {
        if self.project_switch_waiting {
            return;
        }
        let Some(directory) = self.config_directory.clone() else {
            return;
        };
        let path = directory.join(file);
        let task = cx.background_executor().spawn(async move {
            tempest_project::create_config_file(&path, defaults.as_bytes()).map(|()| path)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(path) => this.open_document(path, cx),
                    Err(error) => {
                        let error = Some(tempest_project::jsonc::ConfigError::at(
                            file,
                            "",
                            0,
                            error.to_string(),
                        ));
                        if file == "settings.json" {
                            this.settings_error = error;
                        } else {
                            this.keymap_error = error;
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn configuration_error(&self, a: &ThemeAdapter) -> Option<AnyElement> {
        let error = self
            .settings_error
            .as_ref()
            .or(self.keymap_error.as_ref())
            .or_else(|| self.config_notes.values().next())?;
        let location = format!("{}:{}:{}", error.file, error.line, error.column);
        Some(
            div()
                .debug_selector(|| "config-error".into())
                .flex()
                .items_center()
                .min_w(length(a.scales.space.step_0))
                .max_w(length(a.scales.metric.status_config_error_max_width))
                .gap(length(a.scales.space.step_1_5))
                .text_color(color(a.theme.color.diag_error))
                .child(
                    svg()
                        .path("icons/circle-x.svg")
                        .debug_selector(|| "config-error-icon".into())
                        .text_color(color(a.theme.color.diag_error))
                        .size(length(a.scales.metric.icon_sm))
                        .flex_shrink_0(),
                )
                .child(
                    div()
                        .debug_selector({
                            let location = location.clone();
                            move || format!("config-error-location:{location}")
                        })
                        .flex_shrink_0()
                        .child(location),
                )
                .child(
                    div()
                        .debug_selector(|| "config-error-message".into())
                        .min_w(length(a.scales.space.step_0))
                        .text_ellipsis()
                        .child(error.message.clone()),
                )
                .into_any_element(),
        )
    }

    pub fn show_shell(&mut self, cx: &mut Context<Self>) {
        self.specimen = false;
        cx.notify();
    }

    pub fn show_specimen(&mut self, cx: &mut Context<Self>) {
        self.specimen = true;
        cx.notify();
    }

    pub(crate) fn focus_region(
        &mut self,
        region: FocusRegion,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.blur_evaluate_panel();
        self.blur_watch_editor();
        self.blur_console_input();
        self.blur_agent_chat_composer();
        if region != FocusRegion::Editor {
            self.cancel_symbol_rename(cx);
        }
        self.blur_tests_search();
        self.blur_structure_filter();
        if region != FocusRegion::Dock && self.focus.owns(FocusRegion::Dock) {
            self.deactivate_dock_panel(window, cx);
        }
        self.break_edit_run();
        self.word_expansion = None;
        self.focus.set(region);
        if let Some(project) = &self.project {
            project.update(cx, |tree, cx| {
                tree.set_focused(region == FocusRegion::Tree, cx)
            });
        }
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub fn open_project(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        let project = cx.new(|cx| ProjectTree::new(root.clone(), cx));
        self.attach_project(root, project, cx);
    }

    pub fn attach_project(
        &mut self,
        root: PathBuf,
        project: Entity<ProjectTree>,
        cx: &mut Context<Self>,
    ) {
        self.cancel_tree_edit(cx);
        self.move_dialog = None;
        self.tree_import_notice = None;
        self.refactor.cancel_pending_preview();
        self.close_intentions(cx);
        self.cancel_symbol_rename(cx);
        self.sync_bookmarks(cx);
        self.canonical_file_operation_root = root.canonicalize().ok();
        self.open_bookmarks(&root);
        self.load_dock_layout(cx);
        self.load_analysis(cx);
        self.load_run_configurations(root.clone(), cx);
        self.project_root = Some(root);
        if let Some(generation) = self.active_reveal.take()
            && let Some(old) = &self.project
        {
            old.update(cx, |tree, _| tree.cancel_reveal(generation));
        }
        self.project_ignore = project.read(cx).ignore_matcher();
        self.reveal_rules_changed = true;
        cx.subscribe(
            &project,
            |this, project, matcher: &Arc<tempest_project::IgnoreMatcher>, cx| {
                if this.project.as_ref() == Some(&project) {
                    this.project_ignore = Some(matcher.clone());
                    this.reveal_rules_changed = true;
                    cx.notify();
                }
            },
        )
        .detach();
        cx.subscribe(&project, |this, _, request: &OpenFileRequest, cx| {
            this.restore_editor_from_dock(cx);
            this.open_document(request.0.clone(), cx);
        })
        .detach();
        cx.subscribe(
            &project,
            |this, _, request: &crate::tree::ContextMenuRequest, cx| {
                if this.popup.is_none() {
                    this.open_tree_menu(request.clone(), cx);
                }
            },
        )
        .detach();
        cx.subscribe(
            &project,
            |this, project, _: &crate::tree::PackageManifestChanged, cx| {
                if this.project.as_ref() == Some(&project) {
                    this.invalidate_test_debug_availability(cx);
                    this.refresh_prettier_declarations(true, cx);
                }
            },
        )
        .detach();
        self.attach_history_events(&project, cx);
        self.attach_tailwind_watcher(&project, cx);
        self.attach_alias_watcher(&project, cx);
        self.attach_angular_detection(&project, cx);
        self.attach_sveltekit_routes(&project, cx);
        self.attach_file_watchers(&project, cx);
        self.reset_git_project();
        cx.subscribe(
            &project,
            |this, project, event: &crate::tree::StyleConfigChanged, cx| {
                if this.project.as_ref() == Some(&project) {
                    if event.eslint {
                        this.eslint_config_changed(cx);
                    }
                    this.code_style_config_changed(*event, cx);
                }
            },
        )
        .detach();
        cx.subscribe(
            &project,
            |this, project, _: &crate::stylelint::ConfigChanged, cx| {
                if this.project.as_ref() == Some(&project) {
                    this.stylelint_config_changed(cx);
                }
            },
        )
        .detach();
        self.attach_cargo_run(&project, cx);
        self.project = Some(project);
        self.attach_nav_workbench_project(cx);
        self.sync_python_interpreters(false, cx);
        cx.notify();
    }

    pub fn arrange_settings_error(&mut self, cx: &mut Context<Self>) {
        // Discard any queued pre-scene snapshot before changing the file. The
        // replacement subscription can only read the arranged invalid source.
        self._config_watch_task = None;
        self.config_watcher = None;
        let directory = self
            .config_directory
            .as_ref()
            .expect("scene config directory");
        let source = crate::state::settings::default_file().replace(
            "// \"editor.fontSize\": 13,",
            "\"editor.fontSize\": \"13 pixels; editor font sizes must be whole numbers between 10 and 32\",",
        );
        std::fs::write(directory.join("settings.json"), source).expect("scene settings file");
        self.apply_settings(read_settings(directory), cx);
        self.watch_settings(cx);
        self.open_settings(cx);
    }

    pub fn arrange_settings_error_ready(&self) -> bool {
        self.settings_error.is_some()
            && self.documents.active().is_some_and(|document| {
                self.config_directory.as_ref().is_some_and(|directory| {
                    directory
                        .join("settings.json")
                        .canonicalize()
                        .is_ok_and(|path| document.path == path)
                })
            })
    }

    pub fn start_workbench_scene(
        &mut self,
        step: crate::state::scenes::Step,
        refresh_menus: fn(&mut App),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::state::scenes::Step;
        let root = self.project_root.clone().expect("workbench scene project");
        match step {
            Step::RevealFile if self.dock.showing(ToolWindowId::Project) => {
                self.toggle_project(window, cx)
            }
            Step::StatusFileReadOnly => {
                let directory = self
                    .config_directory
                    .as_ref()
                    .expect("scene config directory");
                std::fs::write(directory.join("bad-utf8.ts"), b"\xff\r\n")
                    .expect("scene read-only CRLF file");
            }
            Step::TypeScriptPicker => {
                self.choose_typescript_version("node_modules/typescript/lib", cx)
            }
            Step::OpenRecentMenu => self.seed_workbench_recent_projects(&root, refresh_menus, cx),
            _ => (),
        }
        self.open_document(root.join("src/session/store.ts"), cx);
        self.focus_editor(window, cx);
    }

    pub fn arrange_workbench_scene(
        &mut self,
        step: crate::state::scenes::Step,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        use crate::state::scenes::Step;
        if !self.documents_ready() || !self.active_syntax_ready() {
            return false;
        }
        let root = self.project_root.clone().expect("workbench scene project");
        match step {
            Step::TreeNewFile
            | Step::TreeRename
            | Step::TreeRenameTelex
            | Step::TreeRenameError => {
                let path = root.join("src/session/store.ts");
                self.arrange_workbench_tree_edit(step, &path, window, cx)
            }
            Step::TrashPrompt => {
                if self.trash_prompt_matches() {
                    return self
                        .dialog
                        .as_ref()
                        .is_some_and(|dialog| dialog.focused == 0);
                }
                let path = root.join("src/session/store.ts");
                if !self.file_operation
                    && self.dialog.is_none()
                    && self
                        .documents
                        .active()
                        .is_some_and(|doc| doc.path == path && doc.file.is_some())
                {
                    self.replace_text_in_range(Some(0..0), "// Unsaved edit\n", window, cx);
                    if self.documents.active().is_some_and(|doc| doc.dirty) {
                        self.request_trash(path, cx);
                    }
                }
                false
            }
            Step::RevealFile => {
                if self.active_reveal.is_none() {
                    self.reveal_active_file(window, cx);
                }
                self.dock.showing(ToolWindowId::Project)
                    && self.project.as_ref().is_some_and(|tree| {
                        tree.read(cx)
                            .workbench_reveal_ready(&root.join("src/session/store.ts"))
                    })
            }
            Step::StatusFile | Step::StatusFileReadOnly => {
                self.arrange_workbench_status(step, &root, cx)
            }
            Step::TypeScriptPicker | Step::TypeScriptPickerUntrusted => {
                let trusted = step == Step::TypeScriptPicker;
                if self.server_trust() != Some(trusted) || self.lsp_status.typescript.is_none() {
                    return false;
                }
                if self.popup.is_none() {
                    self.open_typescript_picker(window, cx);
                }
                self.picker_ready()
                    && self.popup.as_ref().is_some_and(|popup| {
                        let Some(rows) = &popup.typescript else {
                            return false;
                        };
                        let Some(project) = rows
                            .iter()
                            .find(|row| row.source == TypeScriptSource::Project)
                        else {
                            return false;
                        };
                        project.item.enabled == trusted
                            && project.current == trusted
                            && project.annotation()
                                == Some(if trusted {
                                    "Current"
                                } else {
                                    "Requires a trusted folder"
                                })
                            && rows
                                .iter()
                                .any(|row| row.source == TypeScriptSource::Launcher)
                            && popup
                                .state
                                .selected
                                .and_then(|index| popup.state.filtered.get(index))
                                .is_some_and(|row| rows[row.index].current)
                    })
            }
            Step::OpenRecentMenu => self.arrange_project_menu_recents(cx),
            step if crate::run_scenes::owns(step) => self.arrange_run_scene(step, window, cx),
            _ => false,
        }
    }

    fn arrange_workbench_tree_edit(
        &mut self,
        step: crate::state::scenes::Step,
        path: &std::path::Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        use crate::state::scenes::Step;
        if self.tree_edit.is_none() {
            if self
                .menu_target
                .as_ref()
                .is_none_or(|target| target.path != path)
            {
                if let Some(tree) = &self.project {
                    tree.update(cx, |tree, cx| tree.request_context_path(path, cx));
                }
                return false;
            }
            let action = if step == Step::TreeNewFile {
                ActionId::NewFile
            } else {
                ActionId::Rename
            };
            self.run_menu_action(action, window, cx);
            if self.tree_edit.is_some() {
                match step {
                    Step::TreeNewFile => {
                        self.replace_text_in_range(None, "snapshot.ts", window, cx)
                    }
                    Step::TreeRenameTelex => {
                        self.replace_and_mark_text_in_range(None, "tiế", Some(3..3), window, cx)
                    }
                    Step::TreeRenameError => {
                        self.replace_text_in_range(None, "types", window, cx);
                        self.submit_tree_edit(false, cx);
                    }
                    _ => (),
                }
            }
            return false;
        }
        let Some((edit, input)) = self.tree_edit.as_ref().zip(self.line_input.as_ref()) else {
            return false;
        };
        if edit.bounds.is_none() {
            return false;
        }
        match step {
            Step::TreeNewFile => input.text() == "snapshot.ts" && edit.original.is_none(),
            Step::TreeRename => {
                input.text() == "store.ts" && input.selections.selections[0].range() == (0..5)
            }
            Step::TreeRenameTelex => input.text() == "tiế.ts" && input.composition().is_some(),
            Step::TreeRenameError => input.text() == "types.ts" && edit.error.is_some(),
            _ => false,
        }
    }

    fn arrange_workbench_status(
        &mut self,
        step: crate::state::scenes::Step,
        root: &std::path::Path,
        cx: &mut Context<Self>,
    ) -> bool {
        use crate::state::scenes::Step;
        if !self.language_server_settled() || self.lsp_status.typescript.is_none() {
            return false;
        }
        let read_only = step == Step::StatusFileReadOnly;
        let target = if read_only {
            self.config_directory
                .as_ref()
                .expect("scene config directory")
                .join("bad-utf8.ts")
        } else {
            root.join("perf/huge.js")
        };
        let Some(doc) = self.documents.active() else {
            return false;
        };
        // The scratch config directory can be reached through macOS's /tmp symlink.
        if doc.path.file_name() != target.file_name() {
            self.open_document(target, cx);
            return false;
        }
        self.file_status().is_some_and(|status| {
            status.indentation == "4 spaces"
                && if read_only {
                    status.line_ending == "CRLF"
                        && status.encoding == "Not UTF-8"
                        && status.read_only.is_some()
                } else {
                    status.line_ending == "LF"
                        && status.encoding == "UTF-8"
                        && doc.mode.status_text().is_some()
                }
        })
    }

    fn seed_workbench_recent_projects(
        &self,
        root: &std::path::Path,
        refresh_menus: fn(&mut App),
        cx: &mut Context<Self>,
    ) {
        let directory = self
            .config_directory
            .clone()
            .expect("scene config directory");
        let mut store = crate::state::recent_projects::Store::load(directory.clone());
        store
            .remove(root)
            .expect("remove launch project from scene history");
        let fixtures = std::env::current_dir()
            .expect("scene working directory")
            .join("fixtures");
        for name in ["karma-sample", "cypress-sample"] {
            let path = fixtures
                .join(name)
                .canonicalize()
                .expect("recent project fixture");
            store.record(&path).expect("record recent project fixture");
        }
        let last = fixtures
            .join("jest-sample")
            .canonicalize()
            .expect("recent project fixture");
        // Reload the seeded history in the scene's private project-switch store.
        crate::project_switch::install(directory, &last, refresh_menus, cx);
        refresh_menus(cx);
    }

    pub fn arrange_picker(
        &mut self,
        step: crate::state::scenes::Step,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::state::scenes::Step;
        if self.popup.is_some() {
            return;
        }
        let query = match step {
            Step::Palette => {
                self.open_palette(window, cx);
                "re"
            }
            Step::QuickOpen => {
                self.open_quick_open(window, cx);
                "stts"
            }
            Step::RecentFiles => {
                self.open_recent_files(window, cx);
                "vi"
            }
            Step::GoToLine => {
                self.open_go_to_line(window, cx);
                "42:7"
            }
            Step::Switcher => {
                // Establish the previous/current pair through normal activation.
                for name in ["view.tsx", "store.ts"] {
                    if let Some(id) = self
                        .documents
                        .tabs
                        .iter()
                        .find(|doc| doc.name() == name)
                        .map(|doc| doc.id)
                    {
                        self.switch_document(id, window, cx);
                    }
                }
                self.open_tab_switcher(true, window, cx);
                return;
            }
            _ => return,
        };
        self.replace_text_in_range(None, query, window, cx);
    }

    pub fn arrange_multi_caret(&mut self, cx: &mut Context<Self>) {
        use tempest_text::{Selection, SelectionSet};
        let doc = self.documents.active().expect("scene document");
        let buffer = doc.buffer.as_ref().expect("scene buffer");
        let at = |row, text| {
            buffer.line_to_byte(row)
                + buffer
                    .line(row)
                    .expect("scene line")
                    .to_string()
                    .find(text)
                    .expect("scene text")
        };
        let first = at(24, "const");
        let selected = at(25, "const");
        let primary = at(26, "this");
        let id = doc.id;
        let doc = self.documents.get_mut(id).expect("scene document");
        doc.selections = SelectionSet {
            selections: vec![
                Selection::caret(primary),
                Selection::caret(first),
                Selection {
                    anchor: selected + "const".len(),
                    head: selected,
                },
            ],
        };
        doc.selections.normalize();
        doc.viewport.borrow_mut().reveal_caret = true;
        self.reset_caret(cx);
    }

    pub fn arrange_occurrences(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let doc = self.documents.active().expect("scene document");
        let buffer = doc.buffer.as_ref().expect("scene buffer");
        let start = buffer.line_to_byte(17)
            + buffer
                .line(17)
                .expect("scene line")
                .to_string()
                .find("id:")
                .expect("scene identifier");
        self.select_at(start, false, false, cx);
        for _ in 0..2 {
            self.editor_command(ActionId::SelectNextOccurrence, window, cx);
        }
    }

    pub fn arrange_occurrences_ready(&self) -> bool {
        self.editor_selection_count() == 2
            && self
                .occurrence_session()
                .is_some_and(|session| session.highlight)
    }

    pub fn arrange_tree(&mut self, scene: TreeScene, cx: &mut Context<Self>) {
        if let Some(project) = &self.project {
            project.update(cx, |tree, cx| tree.arrange(scene, cx));
        }
    }

    pub fn root_loaded(&self, cx: &App) -> bool {
        self.project
            .as_ref()
            .is_some_and(|tree| tree.read(cx).state.root_loaded())
    }
    pub fn expand_tree_path(&mut self, path: &str, cx: &mut Context<Self>) -> bool {
        self.project
            .as_ref()
            .is_some_and(|tree| tree.update(cx, |tree, cx| tree.expand_path(path, cx)))
    }
    pub fn scroll_tree(&mut self, offset: f32, cx: &mut Context<Self>) {
        if let Some(tree) = &self.project {
            tree.update(cx, |tree, cx| tree.scroll_to_offset(offset, cx));
        }
    }
    pub fn tree_scene_ready(&self, cx: &App) -> bool {
        self.project
            .as_ref()
            .is_some_and(|tree| tree.read(cx).scene_ready())
            && (self.document_scene.is_none() || self.document_scene_ready)
    }

    pub fn focus_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.restore_editor_from_dock(cx);
        self.focus_region(FocusRegion::Editor, window, cx);
        self.reset_caret(cx);
    }

    pub(crate) fn open_line_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_tree_edit(cx);
        self.flush_pending_syntax(cx);
        self.break_edit_run();
        self.line_input = Some(Default::default());
        self.input.line_bounds = None;
        window.focus(&self.focus_handle, cx);
        self.reset_caret(cx);
    }
    pub(crate) fn close_line_input(&mut self, cx: &mut Context<Self>) {
        self.line_input = None;
        self.input.line_bounds = None;
        self.clear_composition();
        self.reset_caret(cx);
    }
    pub(crate) fn text_target(&self) -> Option<&crate::state::line_input::LineInput> {
        if let Some(dialog) = &self.settings_dialog {
            if dialog.page == crate::state::settings_dialog::Page::Todo {
                return Some(&dialog.todo_input);
            }
            if dialog.page == crate::state::settings_dialog::Page::FileWatchers {
                return self
                    .watcher_folder_trusted()
                    .then(|| dialog.watchers.as_ref()?.input())
                    .flatten();
            }
            if dialog.page == crate::state::settings_dialog::Page::Frameworks {
                return (dialog.alias_manual && self.server_trust() == Some(true))
                    .then_some(&dialog.alias_path);
            }
            if dialog.page == crate::state::settings_dialog::Page::Scopes {
                return self.scope_settings()?.input();
            }
            if dialog.page == crate::state::settings_dialog::Page::Python {
                return (self.python_trust() == Some(true)).then_some(&dialog.conda_path);
            }
            if dialog.page == crate::state::settings_dialog::Page::Rust {
                let draft = dialog.rust.as_ref()?;
                return draft.input(draft.focus?);
            }
            if dialog.page == crate::state::settings_dialog::Page::Agents {
                return dialog.agents.as_ref()?.focused_input();
            }
            return (dialog.page == crate::state::settings_dialog::Page::TypeScriptServer
                && !dialog.auto)
                .then_some(&dialog.memory);
        }
        if self.move_dialog.is_some() {
            return self.move_text();
        }
        if self.rename.dialog_open() {
            return self.rename.text();
        }
        if self.breakpoint_popover_focused() {
            return self.breakpoint_popover.as_ref()?.text();
        }
        if self.evaluate_focused() {
            return Some(&self.debug.evaluate_panel.input);
        }
        if self.watch_editor_focused() {
            return self.debug.watch_editor.as_ref().map(|editor| &editor.input);
        }
        if self.debug_console_focused() {
            return Some(&self.debug.console_input.input);
        }
        if self.agent_chat_composer_focused() {
            return Some(&self.agent_chat.composer.input);
        }
        if self.tests_search_focused() {
            return Some(&self.tests_panel.search);
        }
        if self.structure_filter_focused() {
            return Some(&self.structure.filter);
        }
        if self.commit_message_focused() {
            return self.commit.model.as_ref().map(|model| &model.message);
        }
        if let Some(input) = self.find_window_text() {
            return Some(input);
        }
        if self.clone_dialog.is_some() {
            return self.clone_text();
        }
        if self.welcome_search_focused() {
            return self.welcome.as_ref().map(|welcome| &welcome.state.query);
        }
        if self.intentions_input_focused() {
            return self.intentions.as_ref().map(|popup| &popup.input);
        }
        if self.git.stash.form.is_some() {
            return self.stash_text();
        }
        if self.color_picker_focused() {
            return self
                .color_picker
                .as_ref()
                .map(|picker| &picker.session.input);
        }
        crate::state::find::line_target(&self.line_input, &self.find, self.focus.owner())
    }
    pub(crate) fn text_target_mut(&mut self) -> Option<&mut crate::state::line_input::LineInput> {
        let color_picker_focused = self.color_picker_focused();
        if self.settings_dialog.is_some() {
            let trusted = self.watcher_folder_trusted();
            let alias_trusted = self.server_trust() == Some(true);
            let python_trusted =
                self.settings_dialog.as_ref().is_some_and(|dialog| {
                    dialog.page == crate::state::settings_dialog::Page::Python
                }) && self.python_trust() == Some(true);
            let dialog = self.settings_dialog.as_mut()?;
            if dialog.page == crate::state::settings_dialog::Page::Todo {
                return Some(&mut dialog.todo_input);
            }
            if dialog.page == crate::state::settings_dialog::Page::FileWatchers {
                return trusted
                    .then(|| dialog.watchers.as_mut()?.input_mut())
                    .flatten();
            }
            if dialog.page == crate::state::settings_dialog::Page::Frameworks {
                return (dialog.alias_manual && alias_trusted).then_some(&mut dialog.alias_path);
            }
            if dialog.page == crate::state::settings_dialog::Page::Scopes {
                return self
                    .scopes
                    .file_error
                    .is_none()
                    .then(|| dialog.scopes.as_mut()?.input_mut())
                    .flatten();
            }
            if dialog.page == crate::state::settings_dialog::Page::Python {
                return python_trusted.then_some(&mut dialog.conda_path);
            }
            if dialog.page == crate::state::settings_dialog::Page::Rust {
                return dialog.rust.as_mut()?.input_mut();
            }
            if dialog.page == crate::state::settings_dialog::Page::Agents {
                return dialog.agents.as_mut()?.focused_input_mut();
            }
            return (dialog.page == crate::state::settings_dialog::Page::TypeScriptServer
                && !dialog.auto)
                .then_some(&mut dialog.memory);
        }
        if self.move_dialog.is_some() {
            return self.move_text_mut();
        }
        if self.rename.dialog_open() {
            return self.rename.text_mut();
        }
        if self.breakpoint_popover_focused() {
            return self.breakpoint_popover.as_mut()?.text_mut();
        }
        if self.evaluate_focused() {
            return Some(&mut self.debug.evaluate_panel.input);
        }
        if self.watch_editor_focused() {
            return self
                .debug
                .watch_editor
                .as_mut()
                .map(|editor| &mut editor.input);
        }
        if self.debug_console_focused() {
            return Some(&mut self.debug.console_input.input);
        }
        if self.agent_chat_composer_focused() {
            return Some(&mut self.agent_chat.composer.input);
        }
        if self.tests_search_focused() {
            return Some(&mut self.tests_panel.search);
        }
        if self.structure_filter_focused() {
            return Some(&mut self.structure.filter);
        }
        if self.commit_message_focused() {
            return self.commit.model.as_mut().map(|model| &mut model.message);
        }
        if self.find_window_text().is_some() {
            return self.find_window_text_mut();
        }
        let welcome_search_focused = self.welcome_search_focused();
        if self.intentions_input_focused() {
            return self.intentions.as_mut().map(|popup| &mut popup.input);
        }
        if let Some(form) = &mut self.clone_dialog {
            return (self.dialog.is_none() && !self.project_prompt_open)
                .then(|| form.model.focused_mut())
                .flatten();
        }
        if welcome_search_focused {
            return self
                .welcome
                .as_mut()
                .map(|welcome| &mut welcome.state.query);
        }
        if let Some(form) = &mut self.git.stash.form {
            return (self.dialog.is_none()
                && form.model.focus == crate::state::stash::FormFocus::Message)
                .then_some(&mut form.model.message);
        }
        if color_picker_focused {
            return self
                .color_picker
                .as_mut()
                .map(|picker| &mut picker.session.input);
        }
        crate::state::find::line_target_mut(
            &mut self.line_input,
            &mut self.find,
            self.focus.owner(),
        )
    }
    pub(crate) fn line_input_element(&self, cx: &Context<Self>) -> impl IntoElement {
        let owner = cx.entity();
        canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                let focus = owner.read(cx).focus_handle.clone();
                let bounds = owner.update(cx, |view, cx| {
                    let (Some(popup), Some(input)) = (&view.popup, &view.line_input) else {
                        return bounds;
                    };
                    let placeholder = if popup.everywhere.is_some() {
                        "Search everywhere"
                    } else if let Some(branches) = &popup.branches {
                        if matches!(branches.page, crate::state::vcs::Page::Name(_)) {
                            "Branch name"
                        } else {
                            "Filter branches"
                        }
                    } else if popup.state.mode == crate::state::popup::Mode::InputOnly {
                        "Line or line:column"
                    } else if let Some(symbols) = &popup.symbols {
                        match symbols.kind {
                            crate::state::symbols::SymbolList::Structure => "Filter symbols",
                            crate::state::symbols::SymbolList::Workspace => "Type a symbol name",
                            crate::state::symbols::SymbolList::Targets => "Filter targets",
                            crate::state::symbols::SymbolList::Siblings => "",
                        }
                    } else if popup.files.as_ref().is_some_and(|files| files.recent) {
                        "Filter recent files"
                    } else if popup.files.is_some() {
                        "Type a file name"
                    } else if view.attach_picker_live() {
                        crate::attach_picker::QUERY_PLACEHOLDER
                    } else if view.paste_history().is_some() {
                        "Filter clipboard history"
                    } else if let Some(session) = view.move_symbol() {
                        if session.path_mode {
                            "Project-relative file path"
                        } else {
                            "Filter destination files"
                        }
                    } else {
                        "Type a command name"
                    };
                    crate::popup::paint_query(
                        view,
                        crate::popup::QueryPaint {
                            input,
                            placeholder,
                            scroll: &popup.query_scroll,
                            target: crate::state::measurement::Target::LineInput {
                                session: view.popup_generation,
                                revision: input.revision,
                                generation: view.input.composition_generation,
                            },
                        },
                        bounds,
                        window,
                        cx,
                    )
                });
                owner.update(cx, |this, _| this.input.line_bounds = Some(bounds));
                window.handle_input(&focus, ElementInputHandler::new(bounds, owner.clone()), cx);
                let at = crate::measurement::now();
                let view = owner.read(cx);
                if let Some(input) = &view.line_input {
                    crate::measurement::record(|m| {
                        m.edit_painted((0, input.revision, view.input.composition_generation), at)
                    });
                }
            },
        )
        .absolute()
        .size_full()
    }
    pub(crate) fn editor_focused(&self) -> bool {
        self.line_input.is_none()
            && !self.color_picker_active()
            && !self.rename.dialog_open()
            && self.move_dialog.is_none()
            && self.intentions.is_none()
            && self.focus.owns(FocusRegion::Editor)
            && !self.quit_started
            && !self.project_switch_waiting
            && !self.active_document_is_trashing()
            && self.dialog.is_none()
            && self.run_dialog.is_none()
            && self.clone_dialog.is_none()
            && self.menu.is_none()
            && self.git.stash.form.is_none()
    }
    pub(crate) fn find_focused(&self) -> bool {
        self.focus.owns(FocusRegion::Find) && self.line_input.is_none()
    }
    pub fn editor_selection_count(&self) -> usize {
        self.documents
            .active()
            .map_or(0, |doc| doc.selections.selections.len())
    }
    pub fn tooltip_visible(&self) -> bool {
        self.tooltips.visible()
    }

    pub(crate) fn hover_tooltip(&mut self, id: Option<&str>, cx: &mut Context<Self>) {
        if self.tooltips.hover(id) {
            let delay = self.tooltips.delay_ms();
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(delay))
                    .await;
                let _ = this.update(cx, |this, cx| {
                    this.tooltips.tick();
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    pub fn hover_tooltip_when_laid_out(&mut self, id: &'static str, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(10))
                    .await;
                match this.update(cx, |this, cx| {
                    if this.tooltips.has_target(id) {
                        this.hover_tooltip(Some(id), cx);
                        true
                    } else {
                        false
                    }
                }) {
                    Ok(true) | Err(_) => break,
                    Ok(false) => (),
                }
            }
        })
        .detach();
    }

    pub fn request_about(&mut self, cx: &mut Context<Self>) {
        if self.trust_dialog_visible() {
            return;
        }
        self.clear_menu(cx);
        self.tooltips.hide_on_input();
        self.replace_dialog(Some(crate::state::dialog::Dialog::about(
            ActionId::About.spec().title.into(),
            format!("Tempest {}", env!("CARGO_PKG_VERSION")),
        )));
        cx.notify();
    }

    pub fn dismiss_about(&mut self, cx: &mut Context<Self>) {
        self.replace_dialog(None);
        cx.notify();
    }

    pub fn toggle_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_tool_window(ToolWindowId::Project, window, cx)
    }

    fn sync_reveal(&mut self, cx: &mut Context<Self>) {
        let doc = self.documents.active().filter(|doc| doc.key().is_some());
        let cached = self
            .reveal_candidate
            .as_ref()
            .map(|(id, path)| (*id, path.as_path()));
        let changed = doc.map(|doc| (doc.id, doc.path.as_path())) != cached;
        if changed || std::mem::take(&mut self.reveal_rules_changed) {
            self.reveal_rules_changed = false;
            self.reveal_candidate = doc.map(|doc| (doc.id, doc.path.clone()));
            self.can_reveal = doc
                .zip(self.project_root.as_ref())
                .zip(self.project_ignore.as_ref())
                .is_some_and(|((doc, root), matcher)| {
                    doc.path.strip_prefix(root).is_ok_and(|path| {
                        !path.as_os_str().is_empty() && !matcher.is_ignored(path, false)
                    })
                });
            if (changed || !self.can_reveal)
                && let Some(generation) = self.active_reveal.take()
                && let Some(project) = &self.project
            {
                project.update(cx, |tree, _| tree.cancel_reveal(generation));
            }
        }
    }

    pub(crate) fn reveal_active_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_reveal(cx);
        if !self.can_reveal {
            return;
        }
        let Some((id, path)) = self.reveal_candidate.clone() else {
            return;
        };
        if !self.dock.showing(ToolWindowId::Project) {
            self.toggle_project(window, cx);
        }
        if let Some(project) = &self.project {
            let owner = cx.entity().downgrade();
            self.active_reveal =
                Some(project.update(cx, |tree, cx| tree.reveal(path, owner, id, cx)));
            self.focus_region(FocusRegion::Tree, window, cx);
        }
    }

    pub(crate) fn action_context(&self) -> ActionContext {
        let trash_locked = self.active_document_is_trashing();
        let target = self
            .documents
            .active
            .and_then(|id| self.language_action_target(id));
        let mut context = ActionContext {
            has_comment_token: self.documents.active().is_some_and(|doc| {
                tempest_syntax::comment_tokens_for_path(
                    &doc.path,
                    self.config_comment_paths.as_ref(),
                )
                .is_some()
            }),
            editor_focused: self.editor_focused(),
            composing: self.composition().is_some(),
            selection_count: self
                .documents
                .active()
                .map_or(0, |d| d.selections.selections.len()),
            popup_open: self.popup.is_some(),
            tab_switcher_open: self
                .popup
                .as_ref()
                .is_some_and(|popup| popup.tabs.is_some()),
            dialog_open: self.dialog.is_some()
                || self.run_dialog.is_some()
                || self.clone_dialog.is_some()
                || self.save_batch.is_some()
                || self.rename.dialog_open()
                || self.move_dialog.is_some()
                || self.settings_dialog.is_some()
                || self.quit_started,
            run_dialog_text: self.run_dialog.is_some()
                && self.dialog.is_none()
                && self.menu.is_none()
                && self.line_input.is_some(),
            has_active_tab: self.documents.active.is_some(),
            read_only: trash_locked
                || self
                    .documents
                    .active()
                    .is_some_and(|d| d.read_only_reason.is_some()),
            document_writable: !trash_locked
                && !self.active_refactor_document_busy()
                && self
                    .documents
                    .active()
                    .is_some_and(|d| d.buffer.is_some() && d.read_only_reason.is_none()),
            find_open: self.find_open(),
            replace_open: self.replace_open(),
            find_scoped: self.find_open() && self.find.as_ref().is_some_and(|bar| bar.in_selection),
            document_has_selection: self
                .visible_snapshot()
                .is_some_and(|(_, s)| s.selections.iter().any(|selection| !selection.is_empty())),
            has_selection: self
                .visible_snapshot()
                .is_some_and(|(_, s)| s.selections.iter().any(|selection| !selection.is_empty())),
            can_undo: self
                .documents
                .active()
                .is_some_and(|d| d.history.can_undo() || d.completion.pending.is_some())
                || self.composition().is_some(),
            can_redo: self
                .documents
                .active()
                .is_some_and(|d| d.history.can_redo()),
            can_go_to_edit: !self.history_pending
                && (self.history.edit_target().is_some()
                    || !self.documents.history_edits.borrow().is_empty()),
            can_go_back: !self.history_pending
                && self
                    .history
                    .target(crate::state::navigation::Direction::Back)
                    .is_some(),
            can_go_forward: !self.history_pending
                && self
                    .history
                    .target(crate::state::navigation::Direction::Forward)
                    .is_some(),
            server_ready: target.is_some(),
            server_connected: self.language_server_ready(),
            can_complete: self.completion_server_available(),
            json_schema: self
                .documents
                .active
                .is_some_and(|id| self.json_schema_for(id).is_some()),
            large_file: self
                .documents
                .active()
                .is_some_and(|doc| !doc.mode.language_features_enabled()),
            tab_count: self.documents.tabs.len(),
            dirty_count: self.documents.tabs.iter().filter(|d| d.dirty).count(),
            can_reveal: self.can_reveal,
            dock_visible: self.dock.any_visible(),
            dock_focused: self.dock_focused(),
            text_field_target: self.text_target().is_some(),
            editor_region: self.focus.owns(FocusRegion::Editor),
            highlight_covered: self.highlighting_document().is_some(),
            highlighting_status_hidden: self.analysis_status.hidden,
            server_out_of_memory: self.next_server_memory_limit().is_some(),
            web_language_document: self.active_web_server_kind().is_some(),
            web_servers_restartable: self.web_servers_restartable(),
            local_definition: self.local_definition_available(),
            web_action_document: self
                .documents
                .active
                .is_some_and(|id| self.web_action_server_kind(id).is_some()),
            rust_lsp_can_start: self.rust_lsp_can_start(),
            ..Default::default()
        };
        context.popup_open |= self.intentions.is_some();
        if let Some(connection) = &self.lsp_status.connection {
            let capabilities = &connection.capabilities;
            context.can_workspace_symbols = capabilities.workspace_symbol;
            if !context.web_action_document {
                context.can_hover = capabilities.hover;
                context.can_signature = capabilities.signature_help.is_some();
                context.can_type_definition = capabilities.type_definition;
                context.can_implementation = capabilities.implementation;
                context.can_document_symbols = capabilities.document_symbol;
            }
        }
        if let Some(target) = target {
            let capabilities = &target.connection.capabilities;
            context.can_references = capabilities.references;
            context.can_code_action =
                capabilities.code_action.is_some() && self.server_trust() == Some(true);
        }
        context.has_problems = self
            .documents
            .active()
            .is_some_and(|doc| !doc.diagnostics.entries.is_empty());
        context.server_restartable = self.server_trust().is_some()
            && self.project_root.is_some()
            && !self.quit_started
            && !self.lsp_shutdown_started
            && self.lsp_session.is_some()
            && !self.lsp_restart_running;
        context.server_starting = matches!(
            self.lsp_status.state,
            Some(tempest_lsp::lifecycle::State::Starting)
        );
        self.run_action_context(&mut context);
        self.find_window_action_context(&mut context);
        crate::state::find::line_action_context(&mut context, self.text_target());
        self.hunk_action_context(&mut context);
        self.diff_action_context(&mut context);
        self.merge_action_context(&mut context);
        context.git_busy = self.vcs_sync_operation().is_some();
        context.clone_dialog_text = self.clone_text().is_some();
        if self.commit_message_focused() {
            crate::state::find::line_action_context(&mut context, self.text_target());
        }
        context.commit_focus = self.commit_stage_context();
        context.can_toggle_breakpoint = self.can_toggle_breakpoint();
        context.breakpoint_at_caret = self.breakpoint_at_caret();
        context.can_debug_selected = self.can_debug_selected();
        self.debug_action_context(&mut context);
        context.can_quick_evaluate = self.can_quick_evaluate();
        context.can_run_tests_in_file = self.test_run_disabled_reason().is_none();
        context.tests_can_rerun = self.tests_can_rerun();
        context.tests_have_failures = context.tests_can_rerun && self.tests_have_failures();
        context.tests_can_rerun_with_coverage = self.coverage_rerun_disabled_reason().is_none();
        context.can_go_to_test_or_subject = self.can_go_to_test_or_subject();
        context.bottom_dock_visible = self.dock.visible_on(crate::state::dock::Side::Bottom);
        self.dock_action_context(&mut context);
        context.can_close_project = self.project_root.is_some() && self.project_switch_idle();
        self.refactor_action_context(&mut context);
        self.refactor_menu_context(&mut context);
        context.can_rename_symbol = self.rename_target().is_some();
        context.rename_dialog_text = self.rename.text().is_some();
        context.move_dialog_text = self.move_text().is_some();
        context.tree_item_selected = self.menu_target.is_some();
        context.symbol_rename_active = self
            .documents
            .active
            .is_some_and(|id| self.rename.holds(id));
        if context.symbol_rename_active {
            context.can_complete = false;
            context.can_signature = false;
            context.can_code_action = false;
            if !self.rename.dialog_open() {
                context.can_undo = false;
                context.can_redo = false;
                context.workspace_can_undo = false;
                context.workspace_can_redo = false;
            }
        }
        self.problems_window_action_context(&mut context);
        self.eslint_action_context(&mut context);
        self.reformat_action_context(&mut context);
        self.web_language_action_context(&mut context);
        self.save_actions_action_context(&mut context);
        if self.breakpoint_popover_focused() {
            context.can_toggle_breakpoint = false;
            context.has_active_tab = self.text_target().is_some();
        }
        self.call_hierarchy_action_context(&mut context);
        self.editor_view_action_context(&mut context);
        context.can_soft_wrap = self
            .documents
            .active()
            .is_some_and(crate::soft_wrap::can_wrap);
        self.git_history_action_context(&mut context);
        context.dialog_open |= self.git.stash.form.is_some();
        context.stash_dialog_text = self.stash_text().is_some();
        self.refactor_gen_action_context(&mut context);
        self.stylelint_action_context(&mut context);
        self.emmet_action_context(&mut context);
        context.bookmark_target = self.bookmark_target().is_some();
        context.bookmarks_available = self.bookmarks.is_some();
        context.local_definition |= self.framework_definition_generation().is_some();
        context.local_definition |= context.rust_lsp_can_start;
        context.local_definition |= self
            .documents
            .active
            .and_then(|id| self.angular_definition_target(id))
            .and_then(|target| target.definition_generation())
            .is_some();
        context.file_watchers_status = self.has_watcher_status();
        context.local_definition |= self.alias_definition_available();
        context.can_web_complete |=
            !context.symbol_rename_active && self.alias_completion_available();
        self.npm_action_context(&mut context);
        context.can_check_dependency_vulnerabilities = self.can_check_dependency_vulnerabilities();
        context.local_definition |= self.python_definition_generation().is_some();
        self.ruff_intention_action_context(&mut context);
        context.rust_analyzer_install_available = self.rust_analyzer_install_command().is_some();
        context.agent_install_available = self.agent_install_command().is_some();
        context.agent_chat_available =
            self.agent_discovery_scope().is_some() && self.agent_chat_current_file().is_some();
        context.can_run_all_cargo_tests =
            context.can_run_tests_in_file && self.active_rust_test_source();
        context
    }
    pub(crate) fn caret_position(&self) -> Option<String> {
        let (buffer, selections) = self.visible_snapshot()?;
        let (line, column) = buffer.line_col(selections.selections[0].head);
        Some(format!("{line}:{column}"))
    }
}

pub fn navigation_button(id: ActionId, enabled: bool, adapter: &ThemeAdapter) -> Stateful<Div> {
    let icon = match id {
        ActionId::Back => "icons/arrow-left.svg",
        ActionId::Forward => "icons/arrow-right.svg",
        _ => unreachable!("only navigation actions have navigation buttons"),
    };
    let tint = if enabled {
        adapter.theme.color.text_secondary
    } else {
        adapter.theme.color.text_disabled
    };
    div()
        .id(id.spec().title)
        .group(id.spec().title)
        .debug_selector(move || id.spec().title.to_owned())
        .w(length(adapter.scales.metric.toolbar_button_width))
        .h(length(adapter.scales.metric.toolbar_button_height))
        .flex()
        .items_center()
        .justify_center()
        .rounded(length(adapter.scales.radius.sm))
        .text_color(color(tint))
        .on_mouse_down(MouseButton::Left, move |event, _, cx| {
            if enabled || event.click_count >= 2 {
                cx.stop_propagation();
            }
        })
        .when(enabled, |el| {
            el.hover(|style| style.bg(color(adapter.theme.color.fill_hover)))
                .active(|style| style.bg(color(adapter.theme.color.fill_active)))
                .on_click(move |_, window, cx| window.dispatch_action(actions::action(id), cx))
        })
        .child(
            svg()
                .path(icon)
                .size(length(adapter.scales.metric.icon_sm))
                .text_color(color(tint))
                .when(enabled, |icon| {
                    icon.group_hover(id.spec().title, |style| {
                        style.text_color(color(adapter.theme.color.text_primary))
                    })
                }),
        )
}

impl Foundation {
    /// Changes when editor rows, parked rows, or adapter verification change.
    pub fn breakpoint_revision(&self) -> u64 {
        self.documents
            .tabs
            .iter()
            .map(|doc| doc.breakpoints.revision())
            .chain([
                self.documents.breakpoints.revision(),
                self.debug.controller.verification_revision(),
            ])
            .max()
            .unwrap_or_default()
    }
}

impl Render for Foundation {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_view_mode(window, cx);
        self.sync_color_picker();
        self.sync_analysis(cx);
        self.sync_syntax_errors();
        self.show_pending_git_trust(cx);
        self.sync_git_markers(cx);
        self.sync_hunk_popup(cx);
        self.sync_diff_tab(cx);
        self.sync_debug_breakpoints(cx);
        self.sync_test_discovery(cx);
        self.sync_tests_panel(window, cx);
        self.sync_debug_configuration(cx);
        self.sync_test_debug_availability(cx);
        let breakpoint_popover = self.sync_breakpoint_popover(window, cx);
        self.sync_json(cx);
        self.sync_breakpoints_list();
        self.load_git_log(cx);
        self.sync_stash_visibility(cx);
        self.sync_git_history_visibility(cx);
        self.sync_annotations(cx);
        self.sync_agent_discovery(cx);
        self.sync_agent_settings_discovery(cx);
        self.sync_agent_mention(cx);
        self.sync_agent_session_index(cx);
        let adapter = cx.global::<ThemeAdapter>();
        let adapter = adapter.for_view_mode(self.view_mode.mode());
        let font = (
            adapter.code_family(),
            adapter.scales.typography.code_md.size,
            adapter.scales.typography.code_md.line,
        );
        if self.editor_font.as_ref() != Some(&font) {
            self.editor_font = Some(font);
            self.font_sample_recorded = false;
            for document in &self.documents.tabs {
                document.viewport.borrow_mut().invalidate_font();
            }
        }
        self.sync_navigation_history();
        self.sync_reveal(cx);
        // The restart task notifies the view after the old process exits. A
        // newer session may already have reached its final state by then.
        self.restart_for_pending_tsdk(cx);
        self.sync_sveltekit_routes(cx);
        self.sync_file_watchers(window, cx);
        self.sync_status_items(cx);
        self.sync_language_server(cx);
        self.validate_diagnostic_hover();
        self.sync_symbol_rename(cx);
        if !self
            .documents
            .active
            .is_some_and(|id| self.rename.holds(id))
        {
            self.sync_language_features(window, cx);
        }
        if self.dialog.is_some() && self.popup.is_some() {
            self.close_popup(window, cx);
        }
        if self.popup.is_some() || self.dialog.is_some() || self.focus.owns(FocusRegion::Find) {
            self.cancel_tree_edit(cx);
        }
        self.clear_replaced_trash_prompt();
        self.sync_project_switch(window, cx);
        self.replay_opened_folder_when_idle(window, cx);
        self.sync_vcs_cancel();
        self.sync_popup(cx);
        self.sync_find(window, cx);
        if self.dialog.is_some() {
            self.commit_run_dialog_mark(window, cx);
        }
        self.sync_run_dialog_text();
        self.sync_settings_dialog(window, cx);
        self.sync_clone_dialog();
        self.sync_commit(cx);
        self.sync_commit_preview(cx);
        self.sync_find_window(cx);
        self.sync_find_preview(window.viewport_size().width, cx);
        self.sync_refactor_preview_dock(window, cx);
        self.sync_intentions(cx);
        self.sync_intention_bulb(cx);
        self.sync_project_errors(cx);
        self.sync_eslint(cx);
        self.sync_stylelint(cx);
        self.sync_problems_window();
        self.sync_save_actions();
        self.sync_outline(cx);
        self.sync_structure_window(cx);
        self.sync_breadcrumbs();
        self.sync_call_hierarchy(window.viewport_size().width, cx);
        self.sync_inlay_hints(cx);
        self.sync_bookmarks(cx);
        self.sync_bookmarks_window(cx);
        self.sync_todo_window(cx);
        self.sync_navigation_bar(window, cx);
        self.sync_code_vision(cx);
        self.sync_type_info(cx);
        self.sync_quick_definition(cx);
        self.sync_code_style(cx);
        if let Some(id) = self.popup_action.take() {
            if id == ActionId::StageSelection && self.dock.showing(ToolWindowId::Commit) {
                self.focus_commit(self.commit.focus, window, cx);
            }
            window.on_next_frame(move |window, cx| window.dispatch_action(actions::action(id), cx));
        }
        if !self.dock_focused() {
            self.deactivate_dock_panel(window, cx);
        }
        let _span = crate::measurement::WorkSpan::new("shell.build");
        if self.dock.showing(ToolWindowId::Terminal) {
            self.terminal_panel(cx);
        }
        self.sync_run_header_timer(cx);
        self.ensure_npm_scripts(cx);
        let a = cx.global::<ThemeAdapter>();
        let a = a.for_view_mode(self.view_mode.mode());
        if self.specimen {
            if !self.font_sample_recorded {
                specimen::record_font_runs(a, window, cx);
                self.font_sample_recorded = true;
            }
            return specimen::render(a).into_any_element();
        }
        let mut context = self.action_context();
        context.tree_item_selected |= self.selected_move_source(cx).is_some();
        self.terminal_action_context(&mut context, cx);
        self.focused_git_history_action_context(&mut context, cx);
        context.bookmark_file_target = self.file_bookmark_target(cx).is_some();
        let can_zoom_editor =
            self.view_mode.mode() != crate::state::view_mode::ViewMode::Presentation;
        let measuring = crate::measurement::enabled();
        self.tooltips.begin_frame();
        let signature_panel = self.render_signature(a, window, cx);
        let has_signature = signature_panel.is_some();
        let caret_panels = self.render_caret_overlays(signature_panel, a, window, cx);
        let hover_panel = self.render_diagnostic_hover(a, window, cx);
        let language_paint = crate::measurement::LanguagePaint {
            completion: measuring.then(|| self.completion_paint(caret_panels.is_some())),
            current: self
                .documents
                .active()
                .map(|doc| crate::state::requests::Current {
                    session: self.lsp_epoch,
                    generation: self.lsp_status.connection.as_ref().map(|c| c.generation),
                    document: Some(doc.id),
                    version: doc.version,
                    anchor: crate::state::requests::Anchor::None,
                }),
            signature: has_signature,
            usages: self
                .documents
                .active()
                .is_some_and(|d| d.usages.version == d.version && !d.usages.ranges.is_empty()),
            hover: hover_panel.is_some(),
        };
        let key_context = if self.terminal_focused() {
            "Tempest Dock Terminal"
        } else if self.tests_search_focused() || self.structure_filter_focused() {
            "Tempest Dock DockText"
        } else if self.commit_message_focused() {
            "Tempest Dock CommitMessage"
        } else if self.find_window_text().is_some() {
            "Tempest Dock FindField FindResults"
        } else if context.find_results_focus {
            "Tempest Dock FindResults"
        } else if self.watch_editor_focused() {
            "Tempest Dock DockText"
        } else if self.debug_console_focused() {
            "Tempest Dock DockText"
        } else if self.evaluate_focused() {
            "Tempest Evaluate"
        } else if context.dock_focused {
            "Tempest Dock"
        } else if self.find_focused() {
            "Tempest Find"
        } else if self.focus.owns(FocusRegion::Tree) && !context.dialog_open {
            "Tempest ProjectTree"
        } else if self.focus.owns(FocusRegion::NavigationBar) && !context.dialog_open {
            "Tempest NavigationBar"
        } else {
            "Tempest"
        };
        let key_context = self.dock_key_context(key_context);
        let key_context = if self.debug.controller.live() {
            std::borrow::Cow::Owned(format!("{key_context} Debugging"))
        } else {
            std::borrow::Cow::Borrowed(key_context)
        };
        let element = div()
            .id("app-shell")
            .relative()
            .track_focus(&self.focus_handle)
            .key_context(key_context.as_ref())
            .on_action(|_: &actions::Minimize, window, cx| {
                actions::WindowOperation::Minimize.defer(window, cx);
            })
            .on_action(|_: &actions::Zoom, window, cx| {
                actions::WindowOperation::Zoom.defer(window, cx);
            })
            .map(|el| crate::editor_commands::register(el, &context, measuring, cx))
            .map(|el| crate::find::register(el, &context, cx))
            .map(|el| crate::git::register(el, &context, cx))
            .map(|el| crate::hunk_popup::register(el, &context, cx))
            .map(|el| crate::diff_view::register(el, &context, cx))
            .map(|el| crate::merge_view::register(el, &context, cx))
            .map(|el| crate::vcs_widget::register(el, &context, cx))
            .map(|el| crate::vcs_sync::register(el, &context, cx))
            .map(|el| crate::find_window::register(el, &context, cx))
            .map(|el| crate::find_usages::register(el, &context, cx))
            .map(|el| crate::usages_popup::register(el, &context, cx))
            .map(|el| crate::search_everywhere::register(el, &context, cx))
            .map(|el| crate::clone_dialog::register(el, &context, cx))
            .map(|el| crate::move_dialog::register(el, &context, cx))
            .map(|el| crate::language::register(el, &context, cx))
            .map(|el| crate::intentions::register(el, &context, cx))
            .map(|el| crate::rename::register(el, &context, cx))
            .map(|el| crate::refactor_popup::register(el, &context, cx))
            .map(|el| crate::problems_window::register(el, &context, cx))
            .map(|el| crate::eslint::register(el, &context, cx))
            .map(|el| crate::reformat::register(el, &context, cx))
            .map(|el| crate::optimize_imports::register(el, &context, cx))
            .map(|el| self.register_terminal_actions(el, &context, cx))
            .map(|el| self.register_run_actions(el, &context, cx))
            .map(|el| crate::save_actions_status::register(el, &context, cx))
            .map(|el| crate::structure_window::register(el, &context, cx))
            .map(|el| crate::call_hierarchy::register(el, &context, cx))
            .map(|el| crate::recent_locations::register(el, &context, cx))
            .map(|el| crate::inlay_hints::register(el, &context, cx))
            .map(|el| crate::type_info::register(el, &context, cx))
            .map(|el| crate::quick_definition::register(el, &context, cx))
            .map(|el| crate::editor_groups::register(el, &context, cx))
            .map(|el| crate::column::register(el, &context, cx))
            .map(|el| crate::soft_wrap::register(el, &context, cx))
            .map(|el| crate::paste_simple::register(el, &context, cx))
            .map(|el| crate::word_expansion::register(el, &context, cx))
            .map(|el| crate::paste_history::register(el, &context, cx))
            .map(|el| crate::analysis::register(el, &context, cx))
            .map(|el| crate::analysis_status::register(el, &context, cx))
            .map(|el| crate::intentions::stylelint_actions::register(el, &context, cx))
            .map(|el| crate::emmet::register(el, &context, cx))
            .map(|el| self.register_settings_dialog(el, &context, cx, Self::open_settings))
            .map(|el| crate::file_watchers_status::register(el, &context, cx))
            .map(|el| crate::refactor_gen::register(el, &context, cx))
            .map(|el| crate::dependency_audit::register(el, &context, cx))
            .map(|el| crate::python_status::register(el, &context, cx))
            .when(
                self.can_edit_configurations()
                    && ActionId::EditConfigurations.spec().enabled(&context, true),
                |el| {
                    el.on_action(cx.listener(
                        |this, _: &actions::EditConfigurations, window, cx| {
                            this.open_run_dialog(window, cx);
                        },
                    ))
                },
            )
            .when(
                self.can_switch_project(ActionId::OpenFolder.spec(), cx),
                |el| {
                    el.on_action(cx.listener(|this, _: &actions::OpenFolder, window, cx| {
                        this.prompt_for_project(window, cx);
                    }))
                },
            )
            .when(
                self.can_switch_project(ActionId::OpenRecent.spec(), cx),
                |el| {
                    el.when(
                        !crate::project_switch::recent_projects(cx).is_empty(),
                        |el| {
                            el.on_action(cx.listener(|this, _: &actions::OpenRecent, _, cx| {
                                this.expand_open_recent_menu(cx);
                            }))
                        },
                    )
                    .on_action(cx.listener(
                        |this, action: &crate::project_switch::OpenRecentProject, window, cx| {
                            this.request_project_switch(action.path.clone(), window, cx);
                        },
                    ))
                },
            )
            .when(
                ActionId::CommandPalette.spec().enabled(&context, true),
                |el| {
                    el.on_action(
                        cx.listener(|this, _: &actions::CommandPalette, window, cx| {
                            this.open_palette(window, cx)
                        }),
                    )
                },
            )
            .when(
                ActionId::NextRecentTab.spec().enabled(&context, true),
                |el| {
                    el.on_action(cx.listener(|this, _: &actions::NextRecentTab, window, cx| {
                        this.open_tab_switcher(true, window, cx)
                    }))
                },
            )
            .when(
                ActionId::PreviousRecentTab.spec().enabled(&context, true),
                |el| {
                    el.on_action(
                        cx.listener(|this, _: &actions::PreviousRecentTab, window, cx| {
                            this.open_tab_switcher(false, window, cx)
                        }),
                    )
                },
            )
            .on_modifiers_changed(cx.listener(|this, event, window, cx| {
                this.popup_modifiers_changed(event, window, cx)
            }))
            .when(ActionId::RecentFiles.spec().enabled(&context, true), |el| {
                el.on_action(cx.listener(|this, _: &actions::RecentFiles, window, cx| {
                    this.open_recent_files(window, cx)
                }))
            })
            .when(ActionId::GoToLine.spec().enabled(&context, true), |el| {
                el.on_action(cx.listener(|this, _: &actions::GoToLine, window, cx| {
                    this.open_go_to_line(window, cx)
                }))
            })
            .when(ActionId::GoToFile.spec().enabled(&context, true), |el| {
                el.on_action(cx.listener(|this, _: &actions::GoToFile, window, cx| {
                    this.open_quick_open(window, cx)
                }))
            })
            .when(ActionId::Settings.spec().enabled(&context, true), |el| {
                el.on_action(
                    cx.listener(|this, _: &actions::Settings, _, cx| this.open_settings(cx)),
                )
            })
            .when(
                ActionId::KeyboardShortcuts.spec().enabled(&context, true),
                |el| {
                    el.on_action(cx.listener(|this, _: &actions::KeyboardShortcuts, _, cx| {
                        this.open_keymap(cx)
                    }))
                },
            )
            .when(ActionId::Quit.spec().enabled(&context, true), |el| {
                el.on_action(cx.listener(|this, _: &actions::Quit, _, cx| {
                    this.cancel_symbol_rename(cx);
                    this.quit_when_refactor_idle(cx)
                }))
            })
            .when(ActionId::ZoomIn.spec().enabled(&context, true), |el| {
                if !can_zoom_editor {
                    return el;
                }
                el.on_action(cx.listener(|_, _: &actions::ZoomIn, _, cx| {
                    crate::theme_adapter::zoom_editor(Some(1), cx)
                }))
            })
            .when(ActionId::ZoomOut.spec().enabled(&context, true), |el| {
                if !can_zoom_editor {
                    return el;
                }
                el.on_action(cx.listener(|_, _: &actions::ZoomOut, _, cx| {
                    crate::theme_adapter::zoom_editor(Some(-1), cx)
                }))
            })
            .when(ActionId::ActualSize.spec().enabled(&context, true), |el| {
                if !can_zoom_editor {
                    return el;
                }
                el.on_action(cx.listener(|_, _: &actions::ActualSize, _, cx| {
                    crate::theme_adapter::zoom_editor(None, cx)
                }))
            })
            .when(ActionId::CloseWindow.spec().enabled(&context, true), |el| {
                el.on_action(cx.listener(|this, _: &actions::CloseWindow, _, cx| {
                    this.cancel_symbol_rename(cx);
                    this.quit_when_refactor_idle(cx)
                }))
            })
            .when(ActionId::SaveAll.spec().enabled(&context, true), |el| {
                el.on_action(cx.listener(|this, _: &actions::SaveAll, _, cx| {
                    this.cancel_symbol_rename(cx);
                    if !this
                        .documents
                        .active
                        .is_some_and(|id| this.refuse_merge_save(id, cx))
                    {
                        this.save_all(cx);
                    }
                }))
            })
            .when(ActionId::Save.spec().enabled(&context, true), |el| {
                el.on_action(cx.listener(|this, _: &actions::Save, _, cx| {
                    this.cancel_symbol_rename(cx);
                    if let Some(id) = this.documents.active {
                        this.save_document(id, cx);
                    }
                }))
            })
            .when(ActionId::CloseTab.spec().enabled(&context, true), |el| {
                el.on_action(cx.listener(|this, _: &actions::CloseTab, _, cx| {
                    this.cancel_symbol_rename(cx);
                    this.close_editor_tab(cx);
                }))
            })
            .when(ActionId::CloseOthers.spec().enabled(&context, true), |el| {
                el.on_action(cx.listener(|this, _: &actions::CloseOthers, _, cx| {
                    this.cancel_symbol_rename(cx);
                    this.close_editor_group_tabs(true, cx)
                }))
            })
            .when(ActionId::CloseAll.spec().enabled(&context, true), |el| {
                el.on_action(cx.listener(|this, _: &actions::CloseAll, _, cx| {
                    this.cancel_symbol_rename(cx);
                    this.close_editor_group_tabs(false, cx)
                }))
            })
            .when(ActionId::Back.spec().enabled(&context, true), |el| {
                el.on_action(cx.listener(|this, _: &actions::Back, window, cx| {
                    this.navigate_history(crate::state::navigation::Direction::Back, window, cx)
                }))
            })
            .when(ActionId::Forward.spec().enabled(&context, true), |el| {
                el.on_action(cx.listener(|this, _: &actions::Forward, window, cx| {
                    this.navigate_history(crate::state::navigation::Direction::Forward, window, cx)
                }))
            })
            .when(
                ActionId::GoToDefinition.spec().enabled(&context, true),
                |el| {
                    el.on_action(cx.listener(|this, _: &actions::GoToDefinition, _, cx| {
                        this.go_to_definition(cx);
                    }))
                },
            )
            .when(ActionId::Project.spec().enabled(&context, true), |el| {
                el.on_action(cx.listener(|this, _: &actions::Project, window, cx| {
                    this.toggle_project(window, cx)
                }))
            })
            .when(
                ActionId::SelectTypeScriptVersion
                    .spec()
                    .enabled(&context, true),
                |el| {
                    el.on_action(cx.listener(
                        |this, _: &actions::SelectTypeScriptVersion, window, cx| {
                            this.open_typescript_picker(window, cx);
                        },
                    ))
                },
            )
            .when(
                ActionId::RevealInProjectTree.spec().enabled(&context, true),
                |el| {
                    el.on_action(cx.listener(
                        |this, _: &actions::RevealInProjectTree, window, cx| {
                            this.reveal_active_file(window, cx);
                        },
                    ))
                },
            )
            .when(ActionId::About.spec().enabled(&context, true), |el| {
                el.on_action(cx.listener(|this, _: &actions::About, _, cx| this.request_about(cx)))
            })
            .when(ActionId::Undo.spec().enabled(&context, true), |el| {
                el.on_action(cx.listener(|this, _: &actions::Undo, window, cx| {
                    this.editor_action(ActionId::Undo, cx);
                    window.notify_text_input_changed(&this.focus_handle);
                }))
            })
            .when(ActionId::Redo.spec().enabled(&context, true), |el| {
                el.on_action(cx.listener(|this, _: &actions::Redo, window, cx| {
                    this.editor_action(ActionId::Redo, cx);
                    window.notify_text_input_changed(&this.focus_handle);
                }))
            })
            .when(ActionId::Cut.spec().enabled(&context, true), |el| {
                el.on_action(cx.listener(|this, _: &actions::Cut, window, cx| {
                    this.editor_action(ActionId::Cut, cx);
                    window.notify_text_input_changed(&this.focus_handle);
                }))
            })
            .when(ActionId::Copy.spec().enabled(&context, true), |el| {
                el.on_action(cx.listener(|this, _: &actions::Copy, window, cx| {
                    this.editor_action(ActionId::Copy, cx);
                    window.notify_text_input_changed(&this.focus_handle);
                }))
            })
            .when(ActionId::Paste.spec().enabled(&context, true), |el| {
                el.on_action(cx.listener(|this, _: &actions::Paste, window, cx| {
                    this.editor_action(ActionId::Paste, cx);
                    window.notify_text_input_changed(&this.focus_handle);
                }))
            })
            .when(ActionId::SelectAll.spec().enabled(&context, true), |el| {
                el.on_action(cx.listener(|this, _: &actions::SelectAll, window, cx| {
                    this.editor_action(ActionId::SelectAll, cx);
                    window.notify_text_input_changed(&this.focus_handle);
                }))
            })
            .when(
                self.project.is_some() && ActionId::NewFile.spec().enabled(&context, true),
                |el| {
                    el.on_action(cx.listener(|this, _: &actions::NewFile, window, cx| {
                        this.run_refactor_gated_tree_action(ActionId::NewFile, window, cx)
                    }))
                },
            )
            .when(
                self.menu_target.is_some() && self.dialog.is_none() && self.popup.is_none(),
                |el| {
                    el.on_action(cx.listener(|this, _: &actions::Open, window, cx| {
                        this.run_menu_action(ActionId::Open, window, cx)
                    }))
                    .on_action(cx.listener(|this, _: &actions::New, window, cx| {
                        this.run_menu_action(ActionId::New, window, cx)
                    }))
                    .on_action(cx.listener(|this, _: &actions::NewFolder, window, cx| {
                        this.run_refactor_gated_tree_action(ActionId::NewFolder, window, cx)
                    }))
                    .on_action(cx.listener(|this, _: &actions::Rename, window, cx| {
                        this.run_refactor_gated_tree_action(ActionId::Rename, window, cx)
                    }))
                    .on_action(cx.listener(|this, _: &actions::MoveToTrash, window, cx| {
                        this.run_refactor_gated_tree_action(ActionId::MoveToTrash, window, cx)
                    }))
                    .on_action(cx.listener(|this, _: &actions::Expand, window, cx| {
                        this.run_menu_action(ActionId::Expand, window, cx)
                    }))
                    .on_action(cx.listener(|this, _: &actions::Collapse, window, cx| {
                        this.run_menu_action(ActionId::Collapse, window, cx)
                    }))
                    .on_action(cx.listener(
                        |this, _: &actions::CopyRelativePath, window, cx| {
                            this.run_menu_action(ActionId::CopyRelativePath, window, cx)
                        },
                    ))
                },
            )
            .when(
                (self.menu_target.is_some()
                    || self.project_menu_target
                    || self.tab_menu_target.is_some())
                    && self.dialog.is_none()
                    && self.popup.is_none(),
                |el| {
                    el.on_action(cx.listener(|this, _: &actions::CopyPath, window, cx| {
                        this.run_menu_action(ActionId::CopyPath, window, cx)
                    }))
                    .on_action(cx.listener(
                        |this, _: &actions::RevealInFinder, window, cx| {
                            this.run_menu_action(ActionId::RevealInFinder, window, cx)
                        },
                    ))
                },
            )
            .when(
                self.project_root.is_some() && !context.dialog_open && self.popup.is_none(),
                |el| {
                    el.on_action(cx.listener(|this, _: &actions::ProjectMenu, _, cx| {
                        this.toggle_project_menu(cx)
                    }))
                },
            )
            .when(ActionId::Terminal.spec().enabled(&context, true), |el| {
                el.on_action(cx.listener(|this, _: &actions::Terminal, window, cx| {
                    this.toggle_tool_window(ToolWindowId::Terminal, window, cx);
                    if this.dock.showing(ToolWindowId::Terminal) {
                        this.ensure_shell_session(window, cx);
                    }
                }))
            })
            .when(ActionId::NpmScripts.spec().enabled(&context, true), |el| {
                el.on_action(cx.listener(|this, _: &actions::NpmScripts, window, cx| {
                    this.toggle_tool_window(ToolWindowId::NpmScripts, window, cx)
                }))
            })
            .when(ActionId::Services.spec().enabled(&context, true), |el| {
                el.on_action(cx.listener(|this, _: &actions::Services, window, cx| {
                    this.toggle_tool_window(ToolWindowId::Services, window, cx)
                }))
            })
            .when(ActionId::Run.spec().enabled(&context, true), |el| {
                el.on_action(cx.listener(|this, _: &actions::Run, window, cx| {
                    this.toggle_tool_window(ToolWindowId::Run, window, cx)
                }))
            })
            .when(ActionId::Commit.spec().enabled(&context, true), |el| {
                el.on_action(cx.listener(|this, _: &actions::Commit, window, cx| {
                    if this.commit_message_focused() {
                        this.commit_composition();
                    }
                    this.toggle_tool_window(ToolWindowId::Commit, window, cx);
                }))
            })
            .when(
                ActionId::StageSelection.spec().enabled(&context, true),
                |el| {
                    el.on_action(cx.listener(|this, _: &actions::StageSelection, _, cx| {
                        this.stage_commit_selection(cx);
                    }))
                },
            )
            .when(
                ActionId::HideToolWindow.spec().enabled(&context, true),
                |el| {
                    el.on_action(
                        cx.listener(|this, _: &actions::HideToolWindow, window, cx| {
                            this.hide_tool_window(window, cx)
                        }),
                    )
                },
            )
            .when(
                ActionId::ToggleLineBreakpoint
                    .spec()
                    .enabled(&context, true),
                |el| {
                    el.on_action(cx.listener(
                        |this, _: &actions::ToggleLineBreakpoint, window, cx| {
                            this.toggle_caret_breakpoint(false, window, cx);
                        },
                    ))
                },
            )
            .when(
                ActionId::ToggleBreakpointEnabled
                    .spec()
                    .enabled(&context, true),
                |el| {
                    el.on_action(cx.listener(
                        |this, _: &actions::ToggleBreakpointEnabled, window, cx| {
                            this.toggle_caret_breakpoint(true, window, cx);
                        },
                    ))
                },
            )
            .when(
                ActionId::EditBreakpoint.spec().enabled(&context, true),
                |el| {
                    el.on_action(
                        cx.listener(|this, _: &actions::EditBreakpoint, window, cx| {
                            this.edit_caret_breakpoint(window, cx);
                        }),
                    )
                },
            )
            .when(
                ActionId::ShowBreakpoints.spec().enabled(&context, true),
                |el| {
                    el.on_action(
                        cx.listener(|this, _: &actions::ShowBreakpoints, window, cx| {
                            this.show_breakpoints(window, cx);
                        }),
                    )
                },
            )
            .when(
                ActionId::DebugSelected.spec().enabled(&context, true),
                |el| {
                    el.on_action(cx.listener(|this, _: &actions::DebugSelected, window, cx| {
                        this.debug_selected(window, cx);
                    }))
                },
            )
            .map(|el| crate::debug_panel::register(el, &context, self.debug.controller.live(), cx))
            .when(
                ActionId::EvaluateExpression.spec().enabled(&context, true),
                |el| {
                    el.on_action(cx.listener(
                        |this, _: &actions::EvaluateExpression, window, cx| {
                            this.open_evaluate_panel(window, cx);
                        },
                    ))
                },
            )
            .when(
                ActionId::QuickEvaluate.spec().enabled(&context, true),
                |el| {
                    el.on_action(cx.listener(|this, _: &actions::QuickEvaluate, _, cx| {
                        this.quick_evaluate(cx);
                    }))
                },
            )
            .when(
                ActionId::RunTestsInFile.spec().enabled(&context, true),
                |el| {
                    el.on_action(cx.listener(|this, _: &actions::RunTestsInFile, _, cx| {
                        this.run_tests_in_file(cx);
                    }))
                },
            )
            .when(ActionId::Tests.spec().enabled(&context, true), |el| {
                el.on_action(cx.listener(|this, _: &actions::Tests, window, cx| {
                    this.toggle_tool_window(ToolWindowId::Tests, window, cx);
                }))
            })
            .when(ActionId::RerunTests.spec().enabled(&context, true), |el| {
                el.on_action(cx.listener(|this, _: &actions::RerunTests, _, cx| {
                    this.rerun_tests(false, cx);
                }))
            })
            .when(
                ActionId::RerunFailedTests.spec().enabled(&context, true),
                |el| {
                    el.on_action(cx.listener(|this, _: &actions::RerunFailedTests, _, cx| {
                        this.rerun_tests(true, cx);
                    }))
                },
            )
            .when(
                ActionId::GoToTestOrSubject.spec().enabled(&context, true),
                |el| {
                    el.on_action(
                        cx.listener(|this, _: &actions::GoToTestOrSubject, window, cx| {
                            this.go_to_test_or_subject(window, cx);
                        }),
                    )
                },
            )
            .when(
                ActionId::RunTestsWithCoverage
                    .spec()
                    .enabled(&context, true),
                |el| {
                    el.on_action(
                        cx.listener(|this, _: &actions::RunTestsWithCoverage, _, cx| {
                            this.rerun_tests_with_coverage(cx);
                        }),
                    )
                },
            )
            .when(ActionId::RunAllTests.spec().enabled(&context, true), |el| {
                el.on_action(cx.listener(|this, _: &actions::RunAllTests, _, cx| {
                    let _ = this.run_tests(tempest_test::Scope::All, cx);
                }))
            })
            .map(|el| self.register_dock_actions(el, &context, cx))
            .when(
                self.can_switch_project(ActionId::CloseProject.spec(), cx),
                |el| {
                    el.on_action(cx.listener(|this, _: &actions::CloseProject, window, cx| {
                        this.request_close_project(window, cx)
                    }))
                },
            )
            .when(
                ActionId::RefactorPreview.spec().enabled(&context, true),
                |el| {
                    el.on_action(
                        cx.listener(|this, _: &actions::RefactorPreview, window, cx| {
                            this.toggle_tool_window(ToolWindowId::RefactorPreview, window, cx);
                        }),
                    )
                },
            )
            .when(ActionId::Git.spec().enabled(&context, true), |el| {
                el.on_action(cx.listener(|this, _: &actions::Git, window, cx| {
                    this.toggle_tool_window(ToolWindowId::Git, window, cx);
                }))
            })
            .when(
                ActionId::GitShowHistory.spec().enabled(&context, true),
                |el| {
                    el.on_action(
                        cx.listener(|this, _: &actions::GitShowHistory, window, cx| {
                            this.run_menu_action(ActionId::GitShowHistory, window, cx);
                        }),
                    )
                },
            )
            .when(
                ActionId::GitShowHistoryForSelection
                    .spec()
                    .enabled(&context, true),
                |el| {
                    el.on_action(cx.listener(
                        |this, _: &actions::GitShowHistoryForSelection, window, cx| {
                            this.run_menu_action(ActionId::GitShowHistoryForSelection, window, cx);
                        },
                    ))
                },
            )
            .when(
                ActionId::StashChanges.spec().enabled(&context, true),
                |el| {
                    el.on_action(cx.listener(|this, _: &actions::StashChanges, window, cx| {
                        this.open_stash_dialog(window, cx);
                    }))
                },
            )
            .when(ActionId::Annotate.spec().enabled(&context, true), |el| {
                el.on_action(cx.listener(|this, _: &actions::Annotate, _, cx| {
                    this.toggle_annotate(cx);
                }))
            })
            .when(
                ActionId::VcsOperations.spec().enabled(&context, true),
                |el| {
                    el.on_action(cx.listener(|this, _: &actions::VcsOperations, window, cx| {
                        this.open_vcs_operations(window, cx);
                    }))
                },
            )
            .when(ActionId::Coverage.spec().enabled(&context, true), |el| {
                el.on_action(cx.listener(|this, _: &actions::Coverage, window, cx| {
                    this.toggle_tool_window(ToolWindowId::Coverage, window, cx);
                }))
            })
            .map(|el| crate::bookmarks::register(el, &context, cx))
            .map(|el| crate::bookmark_popups::register(el, &context, cx))
            .when(ActionId::Bookmarks.spec().enabled(&context, true), |el| {
                el.on_action(cx.listener(|this, _: &actions::Bookmarks, window, cx| {
                    this.toggle_tool_window(ToolWindowId::Bookmarks, window, cx);
                }))
            })
            .when(ActionId::TodoWindow.spec().enabled(&context, true), |el| {
                el.on_action(cx.listener(|this, _: &actions::TodoWindow, window, cx| {
                    this.toggle_tool_window(ToolWindowId::Todo, window, cx);
                }))
            })
            .when(ActionId::AgentChat.spec().enabled(&context, true), |el| {
                el.on_action(cx.listener(|this, _: &actions::AgentChat, window, cx| {
                    this.toggle_tool_window(ToolWindowId::AgentChat, window, cx);
                }))
            })
            .when(
                ActionId::CopyAgentInstallCommand
                    .spec()
                    .enabled(&context, true),
                |el| {
                    el.on_action(cx.listener(
                        |this, _: &actions::CopyAgentInstallCommand, _, cx| {
                            if let Some(command) = this.agent_install_command() {
                                crate::clipboard_history::write(
                                    ClipboardItem::new_string(command.into()),
                                    cx,
                                );
                            }
                        },
                    ))
                },
            )
            .when(
                ActionId::AskAgentAboutSelection
                    .spec()
                    .enabled(&context, true),
                |el| {
                    el.on_action(cx.listener(
                        |this, _: &actions::AskAgentAboutSelection, window, cx| {
                            this.ask_agent_about_selection(window, cx);
                        },
                    ))
                },
            )
            .when(
                ActionId::AgentsSettings.spec().enabled(&context, true),
                |el| {
                    el.on_action(
                        cx.listener(|this, _: &actions::AgentsSettings, window, cx| {
                            this.open_settings_dialog(
                                crate::state::settings_dialog::Page::Agents,
                                window,
                                cx,
                            );
                        }),
                    )
                },
            )
            .when(
                ActionId::ToggleNavigationBar.spec().enabled(&context, true),
                |el| {
                    el.on_action(
                        cx.listener(|this, _: &actions::ToggleNavigationBar, _, cx| {
                            this.toggle_navigation_bar(cx);
                        }),
                    )
                },
            )
            .when(
                ActionId::JumpToNavigationBar.spec().enabled(&context, true),
                |el| {
                    el.on_action(cx.listener(
                        |this, _: &actions::JumpToNavigationBar, window, cx| {
                            this.jump_to_navigation_bar(window, cx);
                        },
                    ))
                },
            )
            .when(
                ActionId::NewScratchFile.spec().enabled(&context, true),
                |el| {
                    el.on_action(
                        cx.listener(|this, _: &actions::NewScratchFile, window, cx| {
                            this.open_scratch_language_picker(window, cx);
                        }),
                    )
                },
            )
            .map(|el| crate::view_mode::register(el, &context, cx))
            .when(ActionId::QuickSwitch.spec().enabled(&context, true), |el| {
                el.on_action(cx.listener(|this, _: &actions::QuickSwitch, window, cx| {
                    this.open_quick_switch(window, cx);
                }))
            })
            .when(measuring, |el| {
                el.capture_key_down(cx.listener(|this, _, _, _| {
                    let start = crate::measurement::now();
                    this.input.key_started = Some(start);
                    let target = this
                        .documents
                        .active()
                        .map(|d| (d.id, d.version, this.input.composition_generation));
                    crate::measurement::record(|m| {
                        m.input(start);
                        if m.language_phase.is_some()
                            && let Some(target) = target
                        {
                            m.edited(start, target);
                        }
                    });
                }))
                .capture_key_up(cx.listener(|this, _, _, _| {
                    // Release ends the input event; it starts no editor work.
                    this.input.key_started = None;
                }))
            })
            .on_hover(cx.listener(|this, hovered, window, cx| {
                if !hovered {
                    // An occluding child can stop hovering the parent while
                    // the pointer is still inside the diagnostic card.
                    let position = window.mouse_position();
                    if this.diagnostic_hover.shown()
                        && this
                            .diagnostic_card_bounds
                            .get()
                            .contains(position.x.into(), position.y.into())
                    {
                        this.hover_at(position, window, cx);
                        let id = this
                            .tooltips
                            .target_at(position.x.into(), position.y.into());
                        this.hover_tooltip(id.as_deref(), cx);
                    } else {
                        this.hover_at(
                            point(length(f32::NEG_INFINITY), length(f32::NEG_INFINITY)),
                            window,
                            cx,
                        );
                        this.hover_tooltip(None, cx);
                    }
                }
            }))
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|this, _, _, cx| {
                    this.tooltips.hide_on_input();
                    cx.notify();
                }),
            )
            .capture_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                if !this.rename.dialog_open() {
                    this.cancel_symbol_rename(cx);
                }
                if this.tree_edit.as_ref().is_some_and(|edit| {
                    !edit
                        .bounds
                        .is_some_and(|bounds| bounds.contains(&event.position))
                }) {
                    this.submit_tree_edit(true, cx);
                }
                if let Some(popup) = &mut this.popup {
                    popup.query_dragging = false;
                }
            }))
            .capture_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, window, cx| {
                this.dismiss_color_picker_at(event.position, window, cx);
            }))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                if event.pressed_button != Some(MouseButton::Left)
                    && let Some(popup) = &mut this.popup
                {
                    popup.query_dragging = false;
                }
                if this.dialog.is_some() || this.run_dialog.is_some() || this.clone_dialog.is_some()
                {
                    return;
                }
                if this.git.stash.form.is_some() {
                    return;
                }
                if event.pressed_button == Some(MouseButton::Left)
                    && this
                        .popup
                        .as_ref()
                        .is_some_and(|popup| popup.query_dragging)
                {
                    this.query_pointer(event.position, true, 1, window, cx);
                    return;
                }
                if event.pressed_button.is_some() {
                    this.tooltips.hide_on_input();
                    cx.notify();
                    return;
                }
                if this.popup.is_none() {
                    this.hover_at(event.position, window, cx);
                }
                let id = this
                    .tooltips
                    .target_at(event.position.x.into(), event.position.y.into());
                this.hover_tooltip(id.as_deref(), cx);
            }))
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    if let Some(popup) = &mut this.popup {
                        popup.query_dragging = false;
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    if let Some(popup) = &mut this.popup {
                        popup.query_dragging = false;
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.dismiss_intentions_at(event, cx);
                    this.tooltips.hide_on_input();
                    if !this
                        .diagnostic_card_bounds
                        .get()
                        .contains(event.position.x.into(), event.position.y.into())
                    {
                        this.diagnostic_hover.hide();
                    }
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.dismiss_intentions_at(event, cx);
                    this.tooltips.hide_on_input();
                    if !this
                        .diagnostic_card_bounds
                        .get()
                        .contains(event.position.x.into(), event.position.y.into())
                    {
                        this.diagnostic_hover.hide();
                    }
                    cx.notify();
                }),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.drain_pending_accept(cx);
                if this.color_picker_key(event, window, cx) {
                    cx.stop_propagation();
                    return;
                }
                let hover_was_shown =
                    this.diagnostic_hover_visible() || this.signature.showing.is_some();
                this.tooltips.hide_on_input();
                this.diagnostic_hover.hide();
                cx.notify();
                if this.menu.is_some() && this.dialog.is_none() {
                    let effect = this.menu.as_mut().unwrap().state.key(&event.keystroke.key);
                    this.menu_effect(effect, window, cx);
                    cx.stop_propagation();
                    return;
                }
                if this.clone_dialog.is_some() && this.dialog.is_none() {
                    if this.clone_dialog_key(event, window, cx) {
                        cx.stop_propagation();
                    }
                    return;
                }
                if this.dialog.is_some() {
                    let trash = this.trash_prompt_matches();
                    let dialog = this.dialog.as_mut().unwrap();
                    let key = event.keystroke.key.as_str();
                    let key = if trash && key == "enter" {
                        "space"
                    } else {
                        key
                    };
                    if let Some(choice) = dialog.key(
                        key,
                        event.keystroke.modifiers.platform,
                        event.keystroke.modifiers.shift,
                    ) {
                        this.respond_window_dialog(choice, window, cx);
                    } else if matches!(
                        this.dialog.as_ref().map(|d| d.kind),
                        Some(crate::state::dialog::Kind::SafeDelete { .. })
                    ) {
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                if this.run_dialog.is_some() {
                    if this.run_dialog_key(event, window, cx) {
                        cx.stop_propagation();
                    }
                    return;
                }
                if this.git.stash.form.is_some() {
                    if this.stash_dialog_key(event, window, cx) {
                        cx.stop_propagation();
                    }
                    return;
                }
                if this.welcome_key(event, window, cx) {
                    cx.stop_propagation();
                    return;
                }
                if event.keystroke.key == "escape" && this.close_status_popover(cx) {
                    cx.stop_propagation();
                    return;
                }
                if this.evaluate_focused() {
                    if this.evaluate_panel_key(event, window, cx) {
                        cx.stop_propagation();
                    }
                    return;
                }
                if this.breakpoint_popover_focused() {
                    if this.breakpoint_popover_key(event, window, cx) {
                        cx.stop_propagation();
                    }
                    return;
                }
                if this.hunk_popup_key(event, cx) {
                    window.notify_text_input_changed(&this.focus_handle);
                    cx.stop_propagation();
                    return;
                }
                if this.type_info_key(event, cx) {
                    cx.stop_propagation();
                    return;
                }
                if this.quick_definition_key(event, window, cx) {
                    cx.stop_propagation();
                    return;
                }
                if matches!(event.keystroke.key.as_str(), "enter" | "tab")
                    && this.editor_focused()
                    && this.composition().is_some()
                    && this
                        .documents
                        .active()
                        .is_some_and(|doc| doc.merge().is_some())
                {
                    this.commit_composition();
                    this.reset_caret(cx);
                    window.notify_text_input_changed(&this.focus_handle);
                    cx.stop_propagation();
                    return;
                }
                if this.tree_edit.is_some() {
                    this.keep_tree_edit_visible(cx);
                    match event.keystroke.key.as_str() {
                        "enter" => {
                            if this
                                .line_input
                                .as_ref()
                                .is_some_and(|input| input.composition().is_some())
                            {
                                this.commit_composition();
                                this.reset_caret(cx);
                            } else {
                                this.submit_tree_edit(false, cx);
                            }
                        }
                        "escape" if this.cancel_scratch_rename_composition(cx) => (),
                        "escape" => this.cancel_tree_edit(cx),
                        _ => {
                            if this.line_input_key(event, cx) {
                                cx.stop_propagation();
                            }
                            window.notify_text_input_changed(&this.focus_handle);
                            return;
                        }
                    }
                    window.notify_text_input_changed(&this.focus_handle);
                    cx.stop_propagation();
                    return;
                }
                if this.focused_navigation_bar_key(&event.keystroke, window, cx) {
                    cx.stop_propagation();
                    return;
                }
                if this.npm_scripts_key(event, window, cx)
                    || this.services_key(event, cx)
                    || this.commit_key(event, window, cx)
                    || this.find_window_key(event, window, cx)
                    || this.refactor_preview_key(event, window, cx)
                    || this.intentions_key(event, window, cx)
                    || this.unavailable_refactor_key(event, window, cx)
                    || this.symbol_rename_key(event, window, cx)
                    || this.move_dialog_key(event, window, cx)
                    || this.problems_window_key(event, window, cx)
                    || this.structure_window_key(event, window, cx)
                    || this.call_hierarchy_key(event, window, cx)
                    || this.coverage_window_key(event, window, cx)
                    || this.dock_key(event, window, cx)
                {
                    cx.stop_propagation();
                    return;
                }
                if event.keystroke.key == "escape"
                    && this.recent_locations().is_some()
                    && this.popup_key(event, window, cx)
                {
                    cx.stop_propagation();
                    return;
                }
                if event.keystroke.key == "escape"
                    && this.paste_history().is_some()
                    && this.popup_key(event, window, cx)
                {
                    cx.stop_propagation();
                    return;
                }
                if event.keystroke.key == "escape"
                    && this.move_symbol().is_some()
                    && this.popup_key(event, window, cx)
                {
                    cx.stop_propagation();
                    return;
                }
                if this.html_tag_key(event, window, cx) || this.completion_key(event, window, cx) {
                    cx.stop_propagation();
                    return;
                }
                if this.emmet_composing_tab(event, window, cx) {
                    cx.stop_propagation();
                    return;
                }
                if event.keystroke.key == "escape"
                    && this.composition().is_none()
                    && hover_was_shown
                {
                    this.close_signature();
                    cx.stop_propagation();
                    return;
                }
                if event.keystroke.key == "escape"
                    && this.composition().is_none()
                    && this
                        .popup
                        .as_ref()
                        .is_none_or(|popup| popup.usages.is_none() && popup.everywhere.is_none())
                    && this.end_snippet(cx)
                {
                    cx.stop_propagation();
                    return;
                }
                if this.popup.is_some() && this.popup_key(event, window, cx) {
                    cx.stop_propagation();
                    return;
                }
                if this
                    .popup
                    .as_ref()
                    .is_some_and(|popup| popup.tabs.is_some())
                {
                    return;
                }
                if this.find_key(event, window, cx) {
                    cx.stop_propagation();
                    window.notify_text_input_changed(&this.focus_handle);
                    return;
                }
                if this.line_input.is_some() {
                    if this.line_input_key(event, cx) {
                        cx.stop_propagation();
                    }
                    window.notify_text_input_changed(&this.focus_handle);
                    return;
                }
                if this.scratch_tree_key(&event.keystroke, cx) {
                    cx.stop_propagation();
                    return;
                }
                window.notify_text_input_changed(&this.focus_handle);
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(color(a.theme.color.surface_chrome))
            .text_color(color(a.theme.color.text_primary))
            .font_family(a.ui_family())
            .text_size(length(a.scales.typography.ui_md.size))
            .line_height(length(a.scales.typography.ui_md.line))
            .when(measuring, |el| {
                el.child(crate::measurement::input_observer())
            })
            .when(crate::ime::logging(), |el| {
                el.capture_key_down(|event, _, _| crate::ime::key_down(event))
                    .capture_key_up(|event, _, _| crate::ime::key_up(event))
            })
            .child(self.toolbar(a, window))
            .children(self.navigation_bar(a, cx))
            .child(self.dock_body(a, window, cx))
            .child(
                div()
                    .id("statusbar")
                    .debug_selector(|| "statusbar".into())
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, event: &MouseDownEvent, _, cx| {
                            this.open_status_items_context_menu(event.position, cx)
                        }),
                    )
                    .flex_shrink_0()
                    .h(length(a.scales.metric.statusbar_height))
                    .border_t(length(a.scales.border.hairline))
                    .border_color(color(a.theme.color.border_subtle))
                    .px(length(a.scales.space.step_3))
                    .flex()
                    .when(self.view_mode.hides_chrome(), |el| el.hidden())
                    .items_center()
                    .justify_between()
                    .gap(length(a.scales.space.step_4))
                    .text_size(length(a.scales.typography.ui_xs.size))
                    .line_height(length(a.scales.typography.ui_xs.line))
                    .text_color(color(a.theme.color.text_secondary))
                    .child(div().flex_shrink_0().child(self.server_status(a)))
                    .child(
                        crate::status_items::RightGroup::new(a, self.status_items_element(a, cx))
                            .children(self.input.selection_cap.as_ref().map(|_| {
                                div()
                                    .debug_selector(|| "selection-cap-note".into())
                                    .child("Stopped at 1000 selections")
                            }))
                            .children(self.configuration_error(a))
                            .children(self.tree_import_status().map(|message| {
                                div()
                                    .debug_selector(|| "tree-import-notice".into())
                                    .min_w(length(a.scales.space.step_0))
                                    .text_ellipsis()
                                    .child(message)
                            }))
                            .children(self.quality_status(a, cx))
                            .children(self.test_subject_status().map(|text| {
                                div()
                                    .debug_selector(|| "test-subject-status".into())
                                    .min_w(length(a.scales.space.step_0))
                                    .text_ellipsis()
                                    .child(text)
                            }))
                            .children(self.bookmark_status().map(|text| {
                                div()
                                    .debug_selector(|| "bookmark-status".into())
                                    .min_w(length(a.scales.space.step_0))
                                    .text_ellipsis()
                                    .child(text.to_owned())
                            }))
                            .children(self.debug.controller.failure.as_ref().map(|failure| {
                                self.tooltips.anchor(
                                    "debug-status",
                                    crate::state::tooltip::Content::Text(failure.clone()),
                                    div()
                                        .id("debug-status")
                                        .debug_selector(|| "debug-status".into())
                                        .min_w(length(a.scales.space.step_0))
                                        .text_ellipsis()
                                        .text_color(color(a.theme.color.diag_error))
                                        .child(failure.clone()),
                                    a,
                                )
                            }))
                            .children(self.file_status_elements(a))
                            .children(self.column_status())
                            .children(
                                self.documents
                                    .active()
                                    .and_then(|doc| doc.mode.status_text())
                                    .map(|text| {
                                        div()
                                            .debug_selector(|| "large-file-status".into())
                                            .child(text)
                                    }),
                            )
                            .children(self.highlighting_status(a))
                            .children(self.power_save_status(a))
                            .children(self.caret_position().map(|text| {
                                div()
                                    .debug_selector(|| "caret-position".into())
                                    .flex_shrink_0()
                                    .font_features(crate::theme_adapter::tabular_figures())
                                    .child(text)
                            }))
                            .children(self.vcs_sync_status(a))
                            .children(self.untracked_status_element(a)),
                    ),
            )
            .when(
                self.line_input.is_some()
                    && self.popup.is_none()
                    && self.tree_edit.is_none()
                    && self.settings_dialog.is_none()
                    && self.run_dialog.is_none(),
                |el| el.child(self.line_input_element(cx)),
            )
            .children(caret_panels)
            .children(self.render_intentions(a, window, cx))
            .children(self.render_symbol_rename_error(a, window, cx))
            .children(self.render_hunk_popup(a, window, cx))
            .children(
                breakpoint_popover.and_then(|anchor| self.render_breakpoint_popover(anchor, a, cx)),
            )
            .children(hover_panel)
            .children(self.render_annotation_hover(a))
            .children(self.render_type_info(a, window, cx))
            .children(self.render_quick_definition(a, window, cx))
            .children(self.render_color_picker(a, cx))
            .children(self.render_evaluate_panel(a, cx))
            .children(self.render_popup(a, window, cx))
            .children(self.render_run_dialog(a, cx))
            .children(self.render_settings_dialog(a, window, cx))
            .children(self.render_menu(a, window, cx))
            .children(self.render_status_popover(a, window, cx))
            .when_some(
                self.tooltips.render(a, &actions::effective_keymap(cx)),
                |el, tooltip| el.child(tooltip),
            )
            .when_some(self.dialog.as_ref(), |el, dialog| {
                let weak = cx.entity().downgrade();
                el.child(crate::dialog::render(
                    dialog,
                    a,
                    self.safe_delete_importers(a, cx),
                    move |choice, window, cx| {
                        weak.update(cx, |this, cx| {
                            this.respond_window_dialog(choice, window, cx);
                        })
                        .ok();
                    },
                ))
            })
            .children(self.render_clone_dialog(a, cx))
            .children(self.render_symbol_rename_dialog(a, cx))
            .children(self.render_move_dialog(a, cx))
            .children(self.render_install_notice(a, cx))
            .children(self.render_stash_dialog(a, cx))
            .into_any_element();
        crate::measurement::language_frame(element, language_paint)
    }
}

#[cfg(test)]
mod stripe_tests {
    use super::Foundation;
    use crate::state::theme::Appearance;
    use crate::{
        actions,
        state::{focus::FocusRegion, stripe::BUTTONS},
        theme_adapter::ThemeAdapter,
    };
    use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext};

    #[gpui::test]
    fn project_shortcut_hides_and_restores_the_retained_tree(cx: &mut TestAppContext) {
        let fixture = tempfile::Builder::new()
            .prefix("Dự án thử ")
            .tempdir()
            .unwrap();
        std::fs::create_dir(fixture.path().join("src")).unwrap();
        std::fs::write(fixture.path().join("src/a.ts"), "export const a = 1;\n").unwrap();
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
            app.bind_keys(actions::key_bindings(app));
        });
        let window = cx.add_window(|window, cx| {
            let mut shell = Foundation::new(window, cx);
            shell.open_project(fixture.path().to_owned(), cx);
            shell
        });
        let shell = window.root(cx).unwrap();
        cx.run_until_parked();
        shell.update(cx, |shell, cx| {
            assert!(!shell.expand_tree_path("src", cx));
        });
        cx.run_until_parked();
        let tree = shell.read_with(cx, |shell, _| shell.project.clone().unwrap());
        tree.read_with(cx, |tree, _| assert!(tree.state.is_expanded(&[0])));
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        let before = visual.debug_bounds("project-region").unwrap();
        visual.simulate_keystrokes("cmd-1");
        visual.run_until_parked();
        shell.read_with(&visual, |shell, _| {
            assert!(
                !shell
                    .dock
                    .showing(crate::state::dock::ToolWindowId::Project)
            );
            assert!(shell.focus.owns(FocusRegion::Editor));
            assert_eq!(shell.project.as_ref(), Some(&tree));
        });
        assert!(visual.debug_bounds("project-region").is_none());
        let editor = visual.debug_bounds("editor-column").unwrap();
        let adapter = ThemeAdapter::new(Appearance::Dark);
        assert_eq!(f32::from(editor.left()), adapter.scales.metric.stripe_width);
        visual.simulate_keystrokes("cmd-1");
        visual.run_until_parked();
        assert_eq!(visual.debug_bounds("project-region").unwrap(), before);
        tree.read_with(&visual, |tree, _| {
            assert!(tree.state.is_expanded(&[0]));
            assert!(tree.state.is_loaded(&[0]));
            assert_eq!(tree.state.len(), 2);
        });
        let button = visual.debug_bounds("stripe-project").unwrap();
        visual.simulate_mouse_down(button.center(), MouseButton::Left, Modifiers::default());
        visual.simulate_mouse_up(button.center(), MouseButton::Left, Modifiers::default());
        visual.run_until_parked();
        assert!(!shell.read_with(&visual, |shell, _| {
            shell
                .dock
                .showing(crate::state::dock::ToolWindowId::Project)
        }));
    }

    #[gpui::test]
    fn git_stripe_button_matches_the_commit_button_without_a_repository(cx: &mut TestAppContext) {
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
            app.bind_keys(actions::key_bindings(app));
        });
        let window = cx.add_window(|window, cx| Foundation::new(window, cx));
        let shell = window.root(cx).unwrap();
        cx.run_until_parked();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        for (target, key) in [("stripe-git", "cmd-9"), ("stripe-commit", "cmd-k")] {
            let button = visual.debug_bounds(target).unwrap();
            visual.simulate_mouse_down(button.center(), MouseButton::Left, Modifiers::default());
            visual.simulate_mouse_up(button.center(), MouseButton::Left, Modifiers::default());
            visual.run_until_parked();
            assert!(!shell.read_with(&visual, |shell, _| {
                shell.dock.visible_on(crate::state::dock::Side::Bottom)
            }));
            visual.simulate_keystrokes(key);
            visual.run_until_parked();
            assert!(!shell.read_with(&visual, |shell, _| {
                shell.dock.visible_on(crate::state::dock::Side::Bottom)
            }));
        }
        visual.update(|window, app| {
            for button in BUTTONS.iter().filter(|b| !b.action.spec().is_built()) {
                assert!(!window.is_action_available(actions::action(button.action).as_ref(), app));
            }
        });
    }
}

#[cfg(test)]
mod document_tests {
    use super::Foundation;
    use crate::{actions, state::theme::Appearance, theme_adapter::ThemeAdapter};
    use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext};
    use tempest_text::{Change, EditKind, SelectionSet, Transaction};
    fn initialize(cx: &mut TestAppContext) {
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
            app.bind_keys(actions::key_bindings(app));
        });
    }
    #[gpui::test]
    fn arranged_documents_keep_the_first_tab_active_and_its_indicator_inside(
        cx: &mut TestAppContext,
    ) {
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(temp.path().join("src/session")).unwrap();
        for path in ["src/session/store.ts", "src/view.tsx", "bad-utf8.ts"] {
            std::fs::write(
                temp.path().join(path),
                if path == "bad-utf8.ts" {
                    vec![255]
                } else {
                    b"a".to_vec()
                },
            )
            .unwrap();
        }
        initialize(cx);
        let window = cx.add_window(|window, cx| {
            let mut shell = Foundation::new(window, cx);
            shell.open_project(temp.path().into(), cx);
            shell.arrange_documents(false, cx);
            shell
        });
        let shell = window.root(cx).unwrap();
        cx.run_until_parked();
        shell.read_with(cx, |shell, _| {
            assert!(shell.document_scene_ready);
            assert_eq!(shell.documents.active, Some(1));
            assert!(shell.documents.tabs[0].dirty);
            assert!(shell.documents.tabs[2].read_only_reason.is_some());
        });
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        let tab = visual.debug_bounds("document-tab-1").unwrap();
        let indicator = visual.debug_bounds("tab-indicator-1").unwrap();
        assert!(indicator.left() >= tab.left() && indicator.right() <= tab.right());
        assert_eq!(indicator.top(), tab.top());
    }
    #[gpui::test]
    fn file_open_returns_while_a_real_fifo_read_is_blocked(cx: &mut TestAppContext) {
        use std::{
            ffi::CString,
            os::unix::ffi::OsStrExt,
            sync::{
                Arc,
                atomic::{AtomicBool, Ordering},
                mpsc,
            },
            time::Duration,
        };
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("delayed.ts");
        let native = CString::new(path.as_os_str().as_bytes()).unwrap();
        // The FIFO is a real filesystem read that cannot finish until its writer starts.
        assert_eq!(unsafe { libc::mkfifo(native.as_ptr(), 0o600) }, 0);
        let (tx, rx) = mpsc::channel();
        let timed_out = Arc::new(AtomicBool::new(false));
        let timeout = timed_out.clone();
        let writer_path = path.clone();
        let writer = std::thread::spawn(move || {
            if rx.recv_timeout(Duration::from_secs(2)).is_err() {
                timeout.store(true, Ordering::SeqCst);
            }
            std::fs::write(writer_path, b"a").unwrap();
        });
        initialize(cx);
        let window = cx.add_window(|window, cx| Foundation::new(window, cx));
        let shell = window.root(cx).unwrap();
        shell.update(cx, |shell, cx| shell.open_document(path, cx));
        tx.send(()).ok();
        assert!(
            !timed_out.load(Ordering::SeqCst),
            "the UI waited for the file reader"
        );
        cx.run_until_parked();
        writer.join().unwrap();
        shell.read_with(cx, |shell, _| {
            assert_eq!(
                shell
                    .documents
                    .active()
                    .unwrap()
                    .buffer
                    .as_ref()
                    .unwrap()
                    .serialize(),
                "a"
            )
        });
    }
    #[gpui::test]
    fn clicking_a_file_opens_a_tab_and_cmd_w_closes_it(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(temp.path().join("a.ts"), "a").unwrap();
        initialize(cx);
        let window = cx.add_window(|window, cx| {
            let mut shell = Foundation::new(window, cx);
            shell.open_project(temp.path().into(), cx);
            shell
        });
        let shell = window.root(cx).unwrap();
        cx.run_until_parked();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        let row = visual.debug_bounds("tree-row-0").unwrap();
        visual.simulate_mouse_down(row.center(), MouseButton::Left, Modifiers::default());
        visual.run_until_parked();
        shell.read_with(&visual, |shell, _| {
            assert_eq!(shell.documents.tabs.len(), 1);
            assert!(shell.documents.active().unwrap().buffer.is_some());
        });
        visual.simulate_keystrokes("cmd-w");
        visual.run_until_parked();
        assert!(shell.read_with(&visual, |shell, _| shell.documents.tabs.is_empty()));
    }
    #[gpui::test]
    fn switching_tab_scrolls_it_into_view(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        for index in 0..30 {
            std::fs::write(temp.path().join(format!("module-{index:02}.ts")), "a").unwrap();
        }
        initialize(cx);
        let window = cx.add_window(|window, cx| {
            let mut shell = Foundation::new(window, cx);
            for index in 0..30 {
                shell.open_document(temp.path().join(format!("module-{index:02}.ts")), cx);
            }
            shell
        });
        let shell = window.root(cx).unwrap();
        cx.run_until_parked();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        for index in [0, 29, 0] {
            let id = shell.read_with(&visual, |shell, _| shell.documents.tabs[index].id);
            visual.update(|window, cx| {
                shell.update(cx, |shell, cx| shell.switch_document(id, window, cx))
            });
            visual.run_until_parked();
            let bounds = visual
                .debug_bounds(if index == 29 {
                    "document-tab-30"
                } else {
                    "document-tab-1"
                })
                .unwrap();
            let viewport = visual.update(|window, _| window.viewport_size());
            let a = ThemeAdapter::new(Appearance::Dark);
            assert!(
                f32::from(bounds.left())
                    >= a.scales.metric.stripe_width + a.scales.metric.tree_width_default - 1.
            );
            assert!(bounds.right() <= viewport.width);
        }
    }
    #[gpui::test]
    fn dirty_dialog_keys_save_cancel_and_discard(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        initialize(cx);
        let window = cx.add_window(|window, cx| Foundation::new(window, cx));
        let shell = window.root(cx).unwrap();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        for (name, key) in [
            ("cancel.ts", "escape"),
            ("discard.ts", "cmd-d"),
            ("save.ts", "enter"),
        ] {
            let path = temp.path().join(name);
            std::fs::write(&path, "a").unwrap();
            visual.update(|_, cx| {
                shell.update(cx, |shell, cx| shell.open_document(path.clone(), cx))
            });
            visual.run_until_parked();
            let id = shell.read_with(&visual, |shell, _| shell.documents.active.unwrap());
            visual.update(|_, cx| {
                shell.update(cx, |shell, cx| {
                    let doc = shell.documents.get_mut(id).unwrap();
                    doc.apply(
                        &Transaction::new(
                            vec![Change::new(0..0, "x")],
                            SelectionSet::caret(0),
                            SelectionSet::caret(1),
                        ),
                        EditKind::Isolated,
                        std::time::Duration::ZERO,
                    )
                    .unwrap();
                    shell.close_document(id, cx);
                })
            });
            visual.run_until_parked();
            assert!(visual.debug_bounds("modal-panel").is_some());
            visual.simulate_keystrokes(key);
            visual.run_until_parked();
            assert!(visual.debug_bounds("modal-panel").is_none());
            if name == "cancel.ts" {
                assert!(
                    shell.read_with(&visual, |shell, _| shell.documents.get(id).unwrap().dirty)
                );
            } else {
                assert!(shell.read_with(&visual, |shell, _| shell.documents.get(id).is_none()));
            }
            assert_eq!(
                std::fs::read_to_string(path).unwrap(),
                if name == "save.ts" { "xa" } else { "a" }
            );
        }
    }
}

#[cfg(test)]
mod large_file_tests {
    use super::Foundation;
    use crate::{
        state::{file_policy::FILE_THRESHOLDS, theme::Appearance},
        theme_adapter::ThemeAdapter,
    };
    use gpui::{TestAppContext, VisualTestContext};
    #[gpui::test]
    fn large_file_notice_fits_the_right_group_and_follows_the_active_tab(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let large = temp.path().join("large.js");
        std::fs::File::create(&large)
            .unwrap()
            .set_len(FILE_THRESHOLDS.large_file_bytes + 1)
            .unwrap();
        let normal = temp.path().join("normal.js");
        std::fs::write(&normal, "const a = 1;").unwrap();
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
        });
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.open_document(large.clone(), cx);
            view
        });
        let owner = window.root(cx).unwrap();
        cx.run_until_parked();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        let bar = visual.debug_bounds("statusbar").unwrap();
        let notice = visual
            .debug_bounds("large-file-status")
            .expect("actual painted status notice");
        let padding = visual.update(|_, app| app.global::<ThemeAdapter>().scales.space.step_3);
        let widget = visual
            .debug_bounds("highlighting-level")
            .expect("actual painted highlighting widget");
        let position = visual.debug_bounds("caret-position").unwrap();
        let gap = visual.update(|_, app| app.global::<ThemeAdapter>().scales.space.step_4);
        let cluster = visual.debug_bounds("status-items").unwrap();
        let keep_awake = visual.debug_bounds("status-item-keep-awake").unwrap();
        assert!((f32::from(cluster.right() - bar.right()) + padding).abs() < 0.1);
        let cluster_gap = f32::from(keep_awake.left() - position.right());
        assert!(
            (cluster_gap - gap).abs() < 0.1,
            "gap from caret to status items: expected {gap}, got {cluster_gap}",
        );
        let notice_gap = f32::from(widget.left() - notice.right());
        assert!(
            (notice_gap - gap).abs() < 0.1,
            "gap from large-file notice to highlighting widget: expected {gap}, got {notice_gap}",
        );
        let caret_gap = f32::from(position.left() - widget.right());
        assert!(
            (caret_gap - gap).abs() < 0.1,
            "gap from highlighting widget to caret: expected {gap}, got {caret_gap}",
        );
        assert!(notice.left() >= bar.left());
        assert!((f32::from(notice.center().y - bar.center().y)).abs() <= 0.5);
        owner.update(&mut visual, |view, cx| view.open_document(normal, cx));
        visual.run_until_parked();
        assert!(visual.debug_bounds("large-file-status").is_none());
        owner.update(&mut visual, |view, cx| view.open_document(large, cx));
        visual.run_until_parked();
        assert!(visual.debug_bounds("large-file-status").is_some());
    }
}

#[cfg(test)]
#[path = "keymap_tests.rs"]
mod keymap_tests;

#[cfg(test)]
#[path = "zoom_tests.rs"]
mod zoom_tests;

#[cfg(test)]
mod config_identity_tests {
    use super::Foundation;
    use crate::{state::theme::Appearance, theme_adapter::ThemeAdapter};
    use gpui::TestAppContext;
    #[gpui::test]
    fn initial_config_identity_does_not_depend_on_watcher_delivery(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let directory = temp.path().join("config");
        std::fs::create_dir(&directory).unwrap();
        let target = temp.path().join("custom.json");
        std::fs::write(&target, "{}").unwrap();
        std::os::unix::fs::symlink(&target, directory.join("settings.json")).unwrap();
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
            crate::theme_adapter::register_fonts(app);
        });
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::with_settings(window, cx, directory, Ok(Default::default()));
            // Disable watcher delivery before the executor runs, as when registration fails.
            view.config_watcher = None;
            view._config_watch_task = None;
            view
        });
        let owner = window.root(cx).unwrap();
        cx.run_until_parked();
        owner.read_with(cx, |view, _| {
            assert!(
                tempest_syntax::comment_tokens_for_path(
                    target.canonicalize().unwrap(),
                    view.config_comment_paths.as_ref()
                )
                .is_some()
            );
        });
    }
}

/// The watcher installs this callback directly; reload/startup publications are separate.
pub(crate) fn config_identity_poll(
    mut publish: impl FnMut(tempest_syntax::CommentConfigPaths) + Send + 'static,
) -> impl FnMut(&std::path::Path) + Send + 'static {
    move |directory| {
        let paths = tempest_syntax::CommentConfigPaths::resolve(directory);
        publish(paths);
    }
}

impl Foundation {
    /// Controls optional editor aids for a scripted session, independently of settings reloads.
    pub fn set_editor_aids_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.editor_aids_enabled != enabled {
            self.editor_aids_enabled = enabled;
            cx.notify();
        }
    }
}

impl Foundation {
    /// Handles a folder opened outside Tempest through the usual project switch.
    pub fn request_opened_folder(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pending_opened_folder = Some(path);
        self.sync_opened_folder(window, cx);
        cx.notify();
    }

    /// Supply a controlled tool search path before opening documents in a scene.
    pub fn set_scene_language_server_path(&mut self, path: std::ffi::OsString) {
        self.lsp_environment.path = path;
    }
}

const UNTRACKED_STATUS_NOTE_THRESHOLD: usize = 10_000;

impl Foundation {
    pub(crate) fn adopted_untracked_count(&self) -> Option<usize> {
        matches!(self.git.state.repo, crate::state::git::Repo::Ready(_))
            .then_some(self.git.untracked_count)
    }

    fn untracked_status_note(&self) -> Option<String> {
        let count = self
            .adopted_untracked_count()
            .filter(|&count| count >= UNTRACKED_STATUS_NOTE_THRESHOLD)?;
        let digits = count.to_string();
        let mut grouped = String::new();
        for (i, digit) in digits.chars().enumerate() {
            if i > 0 && (digits.len() - i).is_multiple_of(3) {
                grouped.push(',');
            }
            grouped.push(digit);
        }
        Some(format!("{grouped} untracked files — add a .gitignore"))
    }

    fn untracked_status_element(&self, a: &ThemeAdapter) -> Option<Div> {
        self.untracked_status_note().map(|message| {
            div()
                .debug_selector(|| "untracked-status-note".into())
                .min_w(length(a.scales.space.step_0))
                .text_ellipsis()
                .child(message)
        })
    }

    pub fn arrange_untracked_status_scene(&mut self, cx: &mut Context<Self>) {
        if let Some(root) = self.project_root.clone() {
            self.adopt_untracked_scene_status(root, 27_600, cx);
        }
    }

    fn adopt_untracked_scene_status(
        &mut self,
        root: PathBuf,
        count: usize,
        cx: &mut Context<Self>,
    ) {
        self.apply_git_snapshot(Ok(crate::state::git::Ready {
            worktree: root,
            head: tempest_git::Head {
                branch: Some("main".into()),
                oid: None,
            },
            entries: (0..count)
                .map(|index| tempest_git::Entry::Untracked {
                    path: format!("generated/file-{index}.txt").into(),
                })
                .collect(),
            sequence: tempest_git::Sequence::None,
        }));
        cx.notify();
    }
}

#[cfg(test)]
mod untracked_status_tests {
    use super::{Foundation, ThemeAdapter};
    use gpui::{TestAppContext, VisualTestContext};
    use std::path::PathBuf;

    #[gpui::test]
    fn untracked_status_note_follows_the_adopted_count(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_global(ThemeAdapter::new(crate::state::theme::Appearance::Dark));
        });
        let window = cx.add_window(Foundation::new);
        let owner = window.root(cx).unwrap();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        for (count, expected) in [
            (9_999, None),
            (10_000, Some("10,000 untracked files — add a .gitignore")),
            (9_999, None),
        ] {
            owner.update(&mut visual, |view, cx| {
                view.adopt_untracked_scene_status(PathBuf::from("/fixture"), count, cx)
            });
            visual.run_until_parked();
            assert_eq!(
                owner.read_with(&visual, |view, _| view.untracked_status_note()),
                expected.map(str::to_owned)
            );
            assert_eq!(
                visual.debug_bounds("untracked-status-note").is_some(),
                expected.is_some()
            );
        }
    }
}

#[cfg(test)]
mod untracked_status_note_edge_tests {
    use super::{Foundation, ThemeAdapter};
    use gpui::{Entity, TestAppContext, VisualTestContext};
    use std::path::PathBuf;
    use tempest_git::{Change, Entry, GitError, Head, Sequence};

    fn ready(untracked: usize, tracked: usize) -> crate::state::git::Ready {
        crate::state::git::Ready {
            worktree: PathBuf::from("/fixture"),
            head: Head {
                branch: Some("main".into()),
                oid: None,
            },
            entries: (0..untracked)
                .map(|index| Entry::Untracked {
                    path: format!("u-{index}").into(),
                })
                .chain((0..tracked).map(|index| Entry::Tracked {
                    path: format!("t-{index}").into(),
                    orig_path: None,
                    index: Change::Unmodified,
                    worktree: Change::Modified,
                }))
                .collect(),
            sequence: Sequence::None,
        }
    }

    fn workspace(cx: &mut TestAppContext) -> (Entity<Foundation>, VisualTestContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_global(ThemeAdapter::new(crate::state::theme::Appearance::Dark));
        });
        let window = cx.add_window(Foundation::new);
        let owner = window.root(cx).unwrap();
        (owner, VisualTestContext::from_window(window.into(), cx))
    }

    fn adopt(
        owner: &Entity<Foundation>,
        visual: &mut VisualTestContext,
        snapshot: Result<crate::state::git::Ready, GitError>,
    ) -> Option<String> {
        owner.update(visual, |view, cx| {
            view.apply_git_snapshot(snapshot);
            cx.notify();
        });
        visual.run_until_parked();
        let note = owner.read_with(visual, |view, _| view.untracked_status_note());
        assert_eq!(
            visual.debug_bounds("untracked-status-note").is_some(),
            note.is_some()
        );
        note
    }

    #[gpui::test]
    fn untracked_status_note_groups_digits_and_counts_only_untracked(cx: &mut TestAppContext) {
        let (owner, mut visual) = workspace(cx);
        assert_eq!(adopt(&owner, &mut visual, Ok(ready(9_999, 50))), None);
        assert_eq!(
            adopt(&owner, &mut visual, Ok(ready(27_600, 3))).as_deref(),
            Some("27,600 untracked files — add a .gitignore")
        );
        for (count, grouped) in [
            (100_000, "100,000"),
            (999_999, "999,999"),
            (1_000_000, "1,000,000"),
            (1_234_567, "1,234,567"),
        ] {
            owner.update(&mut visual, |view, _| view.git.untracked_count = count);
            assert_eq!(
                owner.read_with(&visual, |view, _| view.untracked_status_note()),
                Some(format!("{grouped} untracked files — add a .gitignore"))
            );
        }
    }

    #[gpui::test]
    fn untracked_status_note_hides_when_git_is_unavailable_or_untrusted(cx: &mut TestAppContext) {
        let (owner, mut visual) = workspace(cx);
        for error in [GitError::GitNotFound, GitError::Untrusted] {
            assert!(adopt(&owner, &mut visual, Ok(ready(10_000, 0))).is_some());
            assert_eq!(adopt(&owner, &mut visual, Err(error)), None);
        }

        // Detecting an untrusted folder replaces the repository state directly.
        assert!(adopt(&owner, &mut visual, Ok(ready(10_000, 0))).is_some());
        owner.update(&mut visual, |view, cx| {
            view.detect_repository(cx);
            cx.notify();
        });
        visual.run_until_parked();
        assert_eq!(
            owner.read_with(&visual, |view, _| view.untracked_status_note()),
            None
        );
        assert!(visual.debug_bounds("untracked-status-note").is_none());
    }
}

impl Foundation {
    pub(crate) fn open_quick_switch_keymap(&mut self, cx: &mut Context<Self>) {
        self.open_configuration("keymap.json", "[]\n".into(), cx);
    }
}

impl Foundation {
    fn attach_nav_workbench_project(&mut self, cx: &mut Context<Self>) {
        let project = self.project.as_ref().unwrap();
        cx.subscribe(
            project,
            |this, project, event: &crate::tree::ProjectFilesChanged, cx| {
                if this.project.as_ref() == Some(&project)
                    && this.bookmarks.as_ref().is_some_and(|store| {
                        store.bookmarks().iter().any(|mark| {
                            event
                                .0
                                .iter()
                                .any(|change| mark.path.starts_with(&change.path))
                        })
                    })
                {
                    this.invalidate_bookmarks_window_files();
                    cx.notify();
                }
            },
        )
        .detach();
        self.todo_window = Default::default();
        cx.subscribe(
            project,
            |this, project, event: &crate::tree::ProjectFilesChanged, cx| {
                if this.project.as_ref() == Some(&project) {
                    this.todo_files_changed(&event.0, cx);
                    this.scopes_file_changed(&event.0, cx);
                }
            },
        )
        .detach();
        cx.subscribe(
            project,
            |this, project, _: &crate::tree::ProjectRescan, cx| {
                if this.project.as_ref() == Some(&project) {
                    this.todo_project_rescan(cx);
                    this.load_scopes(cx);
                }
            },
        )
        .detach();
        self.scopes = Default::default();
        self.scope_host = Default::default();
        if let Some(dialog) = &mut self.settings_dialog {
            dialog.scopes = None;
            if dialog.page == crate::state::settings_dialog::Page::Scopes {
                self.input.line_bounds = None;
            }
        }
        self.load_scopes(cx);
        self.refresh_project_scratches(cx);
        self.reset_code_vision();
        self.watch_code_vision(cx);
    }

    pub(crate) fn todo_ignore_matcher(&self) -> Option<Arc<tempest_project::IgnoreMatcher>> {
        self.project_ignore.clone()
    }
}
