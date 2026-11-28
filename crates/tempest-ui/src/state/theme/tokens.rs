use super::{Color, ItalicSyntaxStyle, Shadow, SyntaxStyle};
use serde::Deserialize;

macro_rules! tokens {
    ($name:ident { $($field:ident : $ty:ty => $key:literal),* $(,)? }) => {
        #[derive(Debug, Deserialize)]
        #[serde(deny_unknown_fields)]
        pub struct $name { $(#[serde(rename = $key)] pub $field: $ty),* }
    };
}

tokens!(Colors {
    editor_snippet_placeholder: Color => "editor.snippet-placeholder",
    editor_snippet_placeholder_active: Color => "editor.snippet-placeholder-active",
    editor_usage_read: Color => "editor.usage-read",
    editor_usage_write: Color => "editor.usage-write",
    hover_code_background: Color => "hover.code-background",
    hover_link: Color => "hover.link",

    surface_chrome: Color => "surface.chrome",
    surface_editor: Color => "surface.editor",
    surface_raised: Color => "surface.raised",
    surface_overlay: Color => "surface.overlay",
    surface_scrim: Color => "surface.scrim",
    fill_hover: Color => "fill.hover",
    fill_active: Color => "fill.active",
    fill_selected: Color => "fill.selected",
    fill_selected_inactive: Color => "fill.selected-inactive",
    border_subtle: Color => "border.subtle",
    border_default: Color => "border.default",
    border_strong: Color => "border.strong",
    text_primary: Color => "text.primary",
    text_secondary: Color => "text.secondary",
    text_muted: Color => "text.muted",
    text_disabled: Color => "text.disabled",
    text_on_accent: Color => "text.on-accent",
    accent_base: Color => "accent.base",
    accent_hover: Color => "accent.hover",
    accent_pressed: Color => "accent.pressed",
    accent_fg: Color => "accent.fg",
    focus_ring: Color => "focus.ring",
    editor_find_match: Color => "editor.find-match",
    editor_find_match_current: Color => "editor.find-match-current",
    editor_find_match_current_border: Color => "editor.find-match-current-border",
    editor_find_scope: Color => "editor.find-scope",
    editor_current_line: Color => "editor.current-line",
    editor_selection: Color => "editor.selection",
    editor_selection_inactive: Color => "editor.selection-inactive",
    editor_caret: Color => "editor.caret",
    editor_caret_secondary: Color => "editor.caret-secondary",
    editor_selection_secondary: Color => "editor.selection-secondary",
    editor_selection_secondary_inactive: Color => "editor.selection-secondary-inactive",
    editor_occurrence: Color => "editor.occurrence",
    editor_occurrence_border: Color => "editor.occurrence-border",
    editor_line_number: Color => "editor.line-number",
    editor_line_number_active: Color => "editor.line-number-active",
    editor_fold_placeholder: Color => "editor.fold-placeholder",
    editor_fold_placeholder_text: Color => "editor.fold-placeholder-text",
    editor_fold_chevron: Color => "editor.fold-chevron",
    editor_fold_chevron_hover: Color => "editor.fold-chevron-hover",
    diag_error: Color => "diag.error",
    diag_warning: Color => "diag.warning",
    diag_info: Color => "diag.info",
    diag_hint: Color => "diag.hint",
    status_ready: Color => "status.ready",
    status_busy: Color => "status.busy",
    status_off: Color => "status.off",
    file_ts: Color => "file.ts",
    file_tsx: Color => "file.tsx",
    file_js: Color => "file.js",
    file_json: Color => "file.json",
    file_default: Color => "file.default",
    folder: Color => "folder",
    picker_match: Color => "picker.match",
    picker_match_disabled: Color => "picker.match-disabled",
    scrollbar_thumb: Color => "scrollbar.thumb",
    scrollbar_thumb_hover: Color => "scrollbar.thumb-hover",
    terminal_ansi_black: Color => "terminal.ansi.black",
    terminal_ansi_red: Color => "terminal.ansi.red",
    terminal_ansi_green: Color => "terminal.ansi.green",
    terminal_ansi_yellow: Color => "terminal.ansi.yellow",
    terminal_ansi_blue: Color => "terminal.ansi.blue",
    terminal_ansi_magenta: Color => "terminal.ansi.magenta",
    terminal_ansi_cyan: Color => "terminal.ansi.cyan",
    terminal_ansi_white: Color => "terminal.ansi.white",
    terminal_ansi_bright_black: Color => "terminal.ansi.bright-black",
    terminal_ansi_bright_red: Color => "terminal.ansi.bright-red",
    terminal_ansi_bright_green: Color => "terminal.ansi.bright-green",
    terminal_ansi_bright_yellow: Color => "terminal.ansi.bright-yellow",
    terminal_ansi_bright_blue: Color => "terminal.ansi.bright-blue",
    terminal_ansi_bright_magenta: Color => "terminal.ansi.bright-magenta",
    terminal_ansi_bright_cyan: Color => "terminal.ansi.bright-cyan",
    terminal_ansi_bright_white: Color => "terminal.ansi.bright-white",
    git_added: Color => "git.added",
    git_modified: Color => "git.modified",
    git_deleted: Color => "git.deleted",
    diff_added_background: Color => "diff.added-background",
    diff_removed_background: Color => "diff.removed-background",
    diff_filler_background: Color => "diff.filler-background",
    merge_conflict_background: Color => "merge.conflict-background",
    merge_resolved_background: Color => "merge.resolved-background",
    usage_read: Color => "usage.read",
    usage_write: Color => "usage.write",
    usage_import: Color => "usage.import",
    breakpoint_enabled: Color => "breakpoint.enabled",
    breakpoint_unverified: Color => "breakpoint.unverified",
    breakpoint_disabled: Color => "breakpoint.disabled",
    editor_paused_line: Color => "editor.paused-line",
    breakpoint_paused_arrow: Color => "breakpoint.paused-arrow",
    debug_variable_name: Color => "debug.variable-name",
    debug_variable_value: Color => "debug.variable-value",
    debug_variable_type: Color => "debug.variable-type",
    test_passed: Color => "test.passed",
    test_failed: Color => "test.failed",
    test_skipped: Color => "test.skipped",
    test_running: Color => "test.running",
    test_idle: Color => "test.idle",
    test_duration: Color => "test.duration",
    intention_bulb: Color => "intention.bulb",
    intention_bulb_error: Color => "intention.bulb-error",
    status_schema_unavailable: Color => "status.schema-unavailable",
    border_disabled: Color => "border.disabled",
    debug_console_input: Color => "debug.console-input",
    debug_console_stderr: Color => "debug.console-stderr",
    debug_console_error: Color => "debug.console-error",
});

tokens!(Syntax {
    keyword: SyntaxStyle => "keyword",
    string: SyntaxStyle => "string",
    string_special: SyntaxStyle => "string.special",
    escape: SyntaxStyle => "escape",
    number: SyntaxStyle => "number",
    constant: SyntaxStyle => "constant",
    constant_builtin: SyntaxStyle => "constant.builtin",
    comment: ItalicSyntaxStyle => "comment",
    function: SyntaxStyle => "function",
    function_method: SyntaxStyle => "function.method",
    function_builtin: SyntaxStyle => "function.builtin",
    constructor: SyntaxStyle => "constructor",
    r#type: SyntaxStyle => "type",
    type_builtin: SyntaxStyle => "type.builtin",
    variable: SyntaxStyle => "variable",
    variable_parameter: SyntaxStyle => "variable.parameter",
    variable_builtin: ItalicSyntaxStyle => "variable.builtin",
    property: SyntaxStyle => "property",
    operator: SyntaxStyle => "operator",
    punctuation_bracket: SyntaxStyle => "punctuation.bracket",
    punctuation_delimiter: SyntaxStyle => "punctuation.delimiter",
    punctuation_special: SyntaxStyle => "punctuation.special",
    tag: SyntaxStyle => "tag",
    attribute: SyntaxStyle => "attribute",
    string_special_key: SyntaxStyle => "string.special.key",
    label: SyntaxStyle => "label",
    embedded: SyntaxStyle => "embedded",
});

tokens!(Shadows {
    popover: Shadow => "popover",
    dialog: Shadow => "dialog",
});

tokens!(TypeScale {
    ui_xs: TypeStyle => "ui.xs",
    ui_sm: TypeStyle => "ui.sm",
    ui_md: TypeStyle => "ui.md",
    ui_md_strong: TypeStyle => "ui.md.strong",
    ui_lg: TypeStyle => "ui.lg",
    code_md: TypeStyle => "code.md",
    code_sm: TypeStyle => "code.sm",
    ui_xs_strong: TypeStyle => "ui.xs.strong",
    ui_sm_strong: TypeStyle => "ui.sm.strong",
    ui_md_medium: TypeStyle => "ui.md.medium",
    ui_welcome_title: TypeStyle => "ui.welcome-title",
});

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypeStyle {
    pub size: f32,
    pub line: f32,
    pub weight: u16,
}

tokens!(Space {
    step_0: f32 => "0",
    step_0_5: f32 => "0.5",
    step_1: f32 => "1",
    step_1_5: f32 => "1.5",
    step_2: f32 => "2",
    step_3: f32 => "3",
    step_4: f32 => "4",
    step_5: f32 => "5",
    step_6: f32 => "6",
    step_8: f32 => "8",
});

tokens!(Radius {
    none: f32 => "none",
    xs: f32 => "xs",
    sm: f32 => "sm",
    md: f32 => "md",
    lg: f32 => "lg",
    full: f32 => "full",
});

tokens!(Border {
    hairline: f32 => "hairline",
    focus: f32 => "focus",
    indicator: f32 => "indicator",
    focus_offset: f32 => "focus-offset",
});

tokens!(Motion {
    completion_accept_wait_ms: f32 => "completion.accept.wait.ms",
    usage_delay_ms: f32 => "usage.delay.ms",

    find_searching_delay_ms: f32 => "find.searching.delay.ms",
    instant: f32 => "instant",
    hover_ms: f32 => "hover.ms",
    press_ms: f32 => "press.ms",
    chevron_ms: f32 => "chevron.ms",
    popover_in_ms: f32 => "popover.in.ms",
    popover_out_ms: f32 => "popover.out.ms",
    dialog_in_ms: f32 => "dialog.in.ms",
    dialog_out_ms: f32 => "dialog.out.ms",
    hover_card_delay_ms: f32 => "hover-card.delay.ms",
    tooltip_delay_ms: f32 => "tooltip.delay.ms",
    caret_blink_after_ms: f32 => "caret.blink.after.ms",
    caret_blink_period_ms: f32 => "caret.blink.period.ms",
    easing_out: String => "easing.out",
    reduced_motion: String => "reduced-motion",
    submenu_open_delay_ms: f32 => "submenu.open.delay.ms",
    menu_close_ms: f32 => "menu.close.ms",
    spinner_period_ms: f32 => "spinner.period.ms",
    find_window_search_delay_ms: f32 => "find-window.search.delay.ms",
    find_window_drain_ms: f32 => "find-window.drain.ms",
});

tokens!(Metric {
    completion_width_min: f32 => "completion.width.min",
    completion_width_max: f32 => "completion.width.max",
    completion_row_height: f32 => "completion.row.height",
    completion_max_rows: f32 => "completion.max-rows",
    completion_kind_icon: f32 => "completion.kind-icon",
    completion_detail_gap: f32 => "completion.detail.gap",
    completion_doc_width: f32 => "completion.doc.width",
    anchored_gap: f32 => "anchored.gap",
    signature_max_width: f32 => "signature.max-width",
    hovercard_max_height: f32 => "hovercard.max-height",
    problems_widget_height: f32 => "problems.widget.height",
    problems_widget_button: f32 => "problems.widget.button",
    scrollbar_mark_width: f32 => "scrollbar.mark.width",
    scrollbar_mark_height: f32 => "scrollbar.mark.height",

    find_row_height: f32 => "find.row.height",
    find_field_height: f32 => "find.field.height",
    find_field_width: f32 => "find.field.width",
    find_field_min_width: f32 => "find.field.min-width",
    find_field_padding_x: f32 => "find.field.padding-x",
    find_toggle_size: f32 => "find.toggle.size",
    find_counter_min_width: f32 => "find.counter.min-width",
    find_message_max_width: f32 => "find.message.max-width",
    titlebar_height: f32 => "titlebar.height",
    tabstrip_height: f32 => "tabstrip.height",
    statusbar_height: f32 => "statusbar.height",
    tree_width_default: f32 => "tree.width.default",
    tree_width_min: f32 => "tree.width.min",
    tree_row_height: f32 => "tree.row.height",
    tree_indent: f32 => "tree.indent",
    tree_chevron_box: f32 => "tree.chevron.box",
    icon_sm: f32 => "icon.sm",
    icon_md: f32 => "icon.md",
    icon_stroke: f32 => "icon.stroke",
    tab_padding_x: f32 => "tab.padding-x",
    tab_min_width: f32 => "tab.min-width",
    tab_max_width: f32 => "tab.max-width",
    tab_close_box: f32 => "tab.close.box",
    gutter_marker_lane: f32 => "gutter.marker-lane",
    gutter_number_min_digits: f32 => "gutter.number-min-digits",
    gutter_pad_left: f32 => "gutter.pad-left",
    gutter_pad_right: f32 => "gutter.pad-right",
    fold_chevron_size: f32 => "fold.chevron-size",
    fold_placeholder_pad_x: f32 => "fold.placeholder-pad-x",
    fold_placeholder_gap: f32 => "fold.placeholder-gap",
    fold_placeholder_closer_gap: f32 => "fold.placeholder-closer-gap",
    caret_width: f32 => "caret.width",
    squiggle_thickness: f32 => "squiggle.thickness",
    hovercard_max_width: f32 => "hovercard.max-width",
    dialog_width: f32 => "dialog.width",
    button_height: f32 => "button.height",
    scrollbar_width: f32 => "scrollbar.width",
    toolbar_button_width: f32 => "toolbar.button.width",
    toolbar_button_height: f32 => "toolbar.button.height",
    toolbar_widget_height: f32 => "toolbar.widget.height",
    toolbar_widget_max_width: f32 => "toolbar.widget.max-width",
    stripe_width: f32 => "stripe.width",
    stripe_button_size: f32 => "stripe.button.size",
    menu_min_width: f32 => "menu.min-width",
    menu_max_width: f32 => "menu.max-width",
    menu_row_height: f32 => "menu.row.height",
    menu_inset: f32 => "menu.inset",
    menu_row_padding_x: f32 => "menu.row.padding-x",
    menu_shortcut_gap: f32 => "menu.shortcut.gap",
    menu_separator_gap: f32 => "menu.separator.gap",
    menu_chevron_size: f32 => "menu.chevron.size",
    tooltip_max_width: f32 => "tooltip.max-width",
    tree_header_height: f32 => "tree.header.height",
    tree_header_tracking_em: f32 => "tree.header.tracking-em",
    tab_dirty_dot: f32 => "tab.dirty-dot",
    tab_lock: f32 => "tab.lock",
    gutter_marker_dot: f32 => "gutter.marker-dot",
    status_dot: f32 => "status.dot",
    squiggle_offset: f32 => "squiggle.offset",
    squiggle_wavelength: f32 => "squiggle.wavelength",
    squiggle_amplitude: f32 => "squiggle.amplitude",
    squiggle_dot: f32 => "squiggle.dot",
    icon_lg: f32 => "icon.lg",
    button_min_width: f32 => "button.min-width",
    dialog_top_fraction: f32 => "dialog.top-fraction",
    scrollbar_inset: f32 => "scrollbar.inset",
    picker_width: f32 => "picker.width",
    picker_input_height: f32 => "picker.input.height",
    picker_input_padding_x: f32 => "picker.input.padding-x",
    picker_row_height: f32 => "picker.row.height",
    picker_max_rows: f32 => "picker.max-rows",
    picker_top_fraction: f32 => "picker.top-fraction",
    switcher_width: f32 => "switcher.width",
    go_to_line_width: f32 => "go-to-line.width",
    status_config_error_max_width: f32 => "status.config-error.max-width",
    dock_height_default: f32 => "dock.height.default",
    dock_height_min: f32 => "dock.height.min",
    dock_editor_min_height: f32 => "dock.editor.min-height",
    dock_tabstrip_height: f32 => "dock.tabstrip.height",
    dock_tab_padding_x: f32 => "dock.tab.padding-x",
    dock_resize_handle: f32 => "dock.resize.handle",
    terminal_padding_x: f32 => "terminal.padding-x",
    terminal_padding_y: f32 => "terminal.padding-y",
    run_header_height: f32 => "run.header.height",
    run_dialog_width: f32 => "run-dialog.width",
    run_dialog_height: f32 => "run-dialog.height",
    run_dialog_list_width: f32 => "run-dialog.list.width",
    toolbar_selector_max_width: f32 => "toolbar.selector.max-width",
    services_list_width: f32 => "services.list.width",
    toolbar_selector_min_width: f32 => "toolbar.selector.min-width",
    gutter_change_lane: f32 => "gutter.change-lane",
    gutter_change_bar: f32 => "gutter.change-bar",
    hunk_popup_max_rows: f32 => "hunk-popup.max-rows",
    diff_header_height: f32 => "diff.header.height",
    diff_number_pad_x: f32 => "diff.number-pad-x",
    merge_connector_width: f32 => "merge.connector.width",
    vcs_popup_width: f32 => "vcs.popup.width",
    clone_dialog_width: f32 => "clone-dialog.width",
    clone_dialog_label_width: f32 => "clone-dialog.label.width",
    form_field_height: f32 => "form.field.height",
    commit_list_width: f32 => "commit.list.width",
    commit_message_min_height: f32 => "commit.message.min-height",
    commit_checkbox_size: f32 => "commit.checkbox.size",
    commit_preview_min_width: f32 => "commit.preview.min-width",
    find_window_session_height: f32 => "find-window.session.height",
    find_window_mask_width: f32 => "find-window.mask.width",
    find_window_tab_max_width: f32 => "find-window.tab.max-width",
    find_window_tree_width: f32 => "find-window.tree.width",
    find_window_preview_min_width: f32 => "find-window.preview.min-width",
    find_window_preview_context_rows: f32 => "find-window.preview.context-rows",
    usages_popup_width: f32 => "usages-popup.width",
    search_everywhere_width: f32 => "search-everywhere.width",
    search_everywhere_section_rows: f32 => "search-everywhere.section.rows",
    search_everywhere_tab_height: f32 => "search-everywhere.tab.height",
    gutter_breakpoint_size: f32 => "gutter.breakpoint-size",
    debug_toolbar_height: f32 => "debug.toolbar.height",
    debug_frames_width: f32 => "debug.frames.width",
    debug_tree_indent: f32 => "debug.tree.indent",
    evaluate_panel_width: f32 => "evaluate.panel.width",
    evaluate_result_max_rows: f32 => "evaluate.result.max-rows",
    gutter_run_lane: f32 => "gutter.run-lane",
    gutter_run_icon_size: f32 => "gutter.run-icon-size",
    tests_tree_width: f32 => "tests.tree.width",
    gutter_run_padding_left: f32 => "gutter.run-padding-left",
    dock_editor_min_width: f32 => "dock.editor.min-width",
    dock_resize_step: f32 => "dock.resize.step",
    toolbar_project_min_width: f32 => "toolbar.project.min-width",
    toolbar_vcs_min_width: f32 => "toolbar.vcs.min-width",
    welcome_width: f32 => "welcome.width",
    intentions_width: f32 => "intentions.width",
    intentions_preview_width: f32 => "intentions.preview.width",
    breakpoint_popover_width: f32 => "breakpoint-popover.width",

});

tokens!(UiFont {
    family: String => "family",
    gpui: String => "gpui",
    bundled: bool => "bundled",
    licence: String => "licence",
});

tokens!(CodeFont {
    family: String => "family",
    bundled: bool => "bundled",
    weights: Vec<String> => "weights",
    licence: String => "licence",
    fallback: Vec<String> => "fallback",
});

tokens!(Fonts {
    ui: UiFont => "ui",
    code: CodeFont => "code",
});

impl Syntax {
    pub fn entries(&self) -> [(&'static str, Color); 27] {
        [
            ("keyword", self.keyword.color),
            ("string", self.string.color),
            ("string.special", self.string_special.color),
            ("escape", self.escape.color),
            ("number", self.number.color),
            ("constant", self.constant.color),
            ("constant.builtin", self.constant_builtin.color),
            ("comment", self.comment.color),
            ("function", self.function.color),
            ("function.method", self.function_method.color),
            ("function.builtin", self.function_builtin.color),
            ("constructor", self.constructor.color),
            ("type", self.r#type.color),
            ("type.builtin", self.type_builtin.color),
            ("variable", self.variable.color),
            ("variable.parameter", self.variable_parameter.color),
            ("variable.builtin", self.variable_builtin.color),
            ("property", self.property.color),
            ("operator", self.operator.color),
            ("punctuation.bracket", self.punctuation_bracket.color),
            ("punctuation.delimiter", self.punctuation_delimiter.color),
            ("punctuation.special", self.punctuation_special.color),
            ("tag", self.tag.color),
            ("attribute", self.attribute.color),
            ("string.special.key", self.string_special_key.color),
            ("label", self.label.color),
            ("embedded", self.embedded.color),
        ]
    }

    pub fn color_for(&self, capture: &str) -> Color {
        let entries = self.entries();
        let mut prefix = capture.strip_prefix('@').unwrap_or(capture);
        loop {
            if let Some((_, color)) = entries.iter().find(|(key, _)| *key == prefix) {
                return *color;
            }
            match prefix.rsplit_once('.') {
                Some((parent, _)) => prefix = parent,
                None => return self.variable.color,
            }
        }
    }
}

impl Colors {
    pub fn fold_placeholder_tinted(&self, diagnostic: Color) -> Color {
        let mut tinted = self.editor_fold_placeholder;
        for (channel, diagnostic) in tinted.0[..3].iter_mut().zip(diagnostic.0) {
            // Blend encoded sRGB channels at 16%, rounding half up.
            *channel = ((84 * u16::from(*channel) + 16 * u16::from(diagnostic) + 50) / 100) as u8;
        }
        tinted
    }

    pub fn entries(&self) -> [(&'static str, Color); 83] {
        [
            (
                "editor.snippet-placeholder",
                self.editor_snippet_placeholder,
            ),
            (
                "editor.snippet-placeholder-active",
                self.editor_snippet_placeholder_active,
            ),
            ("editor.usage-read", self.editor_usage_read),
            ("editor.usage-write", self.editor_usage_write),
            ("hover.code-background", self.hover_code_background),
            ("hover.link", self.hover_link),
            ("surface.chrome", self.surface_chrome),
            ("surface.editor", self.surface_editor),
            ("surface.raised", self.surface_raised),
            ("surface.overlay", self.surface_overlay),
            ("surface.scrim", self.surface_scrim),
            ("fill.hover", self.fill_hover),
            ("fill.active", self.fill_active),
            ("fill.selected", self.fill_selected),
            ("fill.selected-inactive", self.fill_selected_inactive),
            ("border.subtle", self.border_subtle),
            ("border.default", self.border_default),
            ("border.strong", self.border_strong),
            ("text.primary", self.text_primary),
            ("text.secondary", self.text_secondary),
            ("text.muted", self.text_muted),
            ("text.disabled", self.text_disabled),
            ("text.on-accent", self.text_on_accent),
            ("accent.base", self.accent_base),
            ("accent.hover", self.accent_hover),
            ("accent.pressed", self.accent_pressed),
            ("accent.fg", self.accent_fg),
            ("focus.ring", self.focus_ring),
            ("editor.find-match", self.editor_find_match),
            ("editor.find-match-current", self.editor_find_match_current),
            (
                "editor.find-match-current-border",
                self.editor_find_match_current_border,
            ),
            ("editor.find-scope", self.editor_find_scope),
            ("editor.current-line", self.editor_current_line),
            ("editor.selection", self.editor_selection),
            ("editor.selection-inactive", self.editor_selection_inactive),
            ("editor.caret", self.editor_caret),
            ("editor.caret-secondary", self.editor_caret_secondary),
            (
                "editor.selection-secondary",
                self.editor_selection_secondary,
            ),
            (
                "editor.selection-secondary-inactive",
                self.editor_selection_secondary_inactive,
            ),
            ("editor.occurrence", self.editor_occurrence),
            ("editor.occurrence-border", self.editor_occurrence_border),
            ("editor.line-number", self.editor_line_number),
            ("editor.line-number-active", self.editor_line_number_active),
            ("diag.error", self.diag_error),
            ("diag.warning", self.diag_warning),
            ("diag.info", self.diag_info),
            ("diag.hint", self.diag_hint),
            ("status.ready", self.status_ready),
            ("status.busy", self.status_busy),
            ("status.off", self.status_off),
            ("file.ts", self.file_ts),
            ("file.tsx", self.file_tsx),
            ("file.js", self.file_js),
            ("file.json", self.file_json),
            ("file.default", self.file_default),
            ("folder", self.folder),
            ("picker.match", self.picker_match),
            ("picker.match-disabled", self.picker_match_disabled),
            ("scrollbar.thumb", self.scrollbar_thumb),
            ("scrollbar.thumb-hover", self.scrollbar_thumb_hover),
            ("terminal.ansi.black", self.terminal_ansi_black),
            ("terminal.ansi.red", self.terminal_ansi_red),
            ("terminal.ansi.green", self.terminal_ansi_green),
            ("terminal.ansi.yellow", self.terminal_ansi_yellow),
            ("terminal.ansi.blue", self.terminal_ansi_blue),
            ("terminal.ansi.magenta", self.terminal_ansi_magenta),
            ("terminal.ansi.cyan", self.terminal_ansi_cyan),
            ("terminal.ansi.white", self.terminal_ansi_white),
            (
                "terminal.ansi.bright-black",
                self.terminal_ansi_bright_black,
            ),
            ("terminal.ansi.bright-red", self.terminal_ansi_bright_red),
            (
                "terminal.ansi.bright-green",
                self.terminal_ansi_bright_green,
            ),
            (
                "terminal.ansi.bright-yellow",
                self.terminal_ansi_bright_yellow,
            ),
            ("terminal.ansi.bright-blue", self.terminal_ansi_bright_blue),
            (
                "terminal.ansi.bright-magenta",
                self.terminal_ansi_bright_magenta,
            ),
            ("terminal.ansi.bright-cyan", self.terminal_ansi_bright_cyan),
            (
                "terminal.ansi.bright-white",
                self.terminal_ansi_bright_white,
            ),
            ("intention.bulb", self.intention_bulb),
            ("intention.bulb-error", self.intention_bulb_error),
            ("status.schema-unavailable", self.status_schema_unavailable),
            ("border.disabled", self.border_disabled),
            ("debug.console-input", self.debug_console_input),
            ("debug.console-stderr", self.debug_console_stderr),
            ("debug.console-error", self.debug_console_error),
        ]
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn generic_color_entries_exclude_fold_tokens() {
        use crate::state::theme::{Appearance, Theme};

        for appearance in [Appearance::Dark, Appearance::Light] {
            let theme = Theme::load(appearance).unwrap();
            let entries = theme.color.entries();
            assert_eq!(
                entries.len(),
                83,
                "fold colors duplicated in generic contrast entries"
            );
            assert!(
                entries
                    .iter()
                    .all(|(key, _)| !key.starts_with("editor.fold-"))
            );
        }
    }
}
